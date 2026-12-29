//! The key of a person's files (ADR-0534): made, kept beside the files for
//! their passphrase, and given to WolfFS while they are here.

use wolfos_model::file_seal::{Cipher, Kept, Kind, Stage};
use wolfos_model::vault::{self, KEY, Record};

use crate::desktop_session::random;
use crate::file_cipher::FileCipher;
use crate::serial;
use crate::terminal_window::desk::{Desk, DeskError};
use crate::vault::{share, shared_with};
use crate::wolf_files::Files;

/// The key of whoever is here, and what turns their files with it.
struct Keys {
    key: [u8; KEY],
    cipher: Option<FileCipher>,
}
static mut KEYS: Keys = Keys { key: [0; KEY], cipher: None };

/// Take `key` as that of whoever is here. Boot CPU only, and only while no
/// volume has the one before.
#[inline(never)]
fn take(key: [u8; KEY]) -> Option<&'static dyn Cipher> {
    // SAFETY: boot CPU only, and as said above nothing refers to it.
    let keys = unsafe { &mut *(&raw mut KEYS) };
    keys.key = key;
    keys.cipher = FileCipher::new(&key);
    keys.cipher.as_ref().map(|cipher| cipher as &dyn Cipher)
}

/// The key, while there is one.
fn key() -> [u8; KEY] {
    // SAFETY: boot CPU only; nothing writes it meanwhile.
    unsafe { *(&raw const KEYS.key) }
}

/// Nobody is here any more, or nothing is sealed: the volume has no keys, and
/// nor has the memory.
pub fn forget(files: &Files<'_>) {
    if !matches!(files.seal_kind(), Kind::Open | Kind::Locked) {
        return;
    }
    // SAFETY: boot CPU only; the volume has given the reference back.
    let keys = unsafe { &mut *(&raw mut KEYS) };
    vault::wipe(&mut keys.key);
    // The round keys are overwritten by those of no key.
    if keys.cipher.is_some() {
        keys.cipher = FileCipher::new(&[0; KEY]);
        core::hint::black_box(&keys.cipher);
        keys.cipher = None;
    }
}

/// Have the files of whoever is here, with the private half that their
/// passphrase gave. If they can't be had they stay locked.
#[inline(never)]
pub fn open(files: &mut Files<'_>, record: &Record, private: &[u8; KEY]) {
    let Some((kept, _)) = files.read_key(Some(record)) else {
        serial::write_line("WOLFOS_FILES_LOCKED reason=no_key_file");
        return;
    };
    let mut shared = shared_with(kept.once, private);
    let key = kept.open(&record.public, &shared);
    vault::wipe(&mut shared);
    let Some(mut key) = key else {
        serial::write_line("WOLFOS_FILES_LOCKED reason=key_file_damaged");
        return;
    };
    let cipher = take(key);
    vault::wipe(&mut key);
    let Some(cipher) = cipher else { return };
    files.give_keys(cipher, kept.stage == Stage::Opening, kept.stage != Stage::Sealed);
    if files.seal_stage() != Some(kept.stage) {
        // There is something new to be sealed: the work starts over.
        note(files, record);
    }
    files.drop_other_keys(record);
    serial::write_fmt(format_args!("WOLFOS_FILES_OPENED kind={}\n", name(files.seal_kind())));
}

/// Keep the key for the passphrase of `record`, which has just been chosen.
/// The one for the passphrase before is there still.
#[inline(never)]
pub fn rewrap(files: &mut Files<'_>, record: &Record) -> Result<(), &'static str> {
    let Some(stage) = files.seal_stage() else { return Ok(()) };
    keep(files, record, stage)
}

fn keep(files: &mut Files<'_>, record: &Record, stage: Stage) -> Result<(), &'static str> {
    const NOT: &str = "the key of your files could not be saved";
    let (once, mut shared) = share(record).map_err(|_| "this machine has no random numbers")?;
    let mut key = key();
    let kept = Kept::new(&key, stage, once, &record.public, &shared);
    vault::wipe(&mut key);
    vault::wipe(&mut shared);
    files.keep_key(record, &kept.ok_or(NOT)?).map_err(|_| NOT)
}

/// Note the stage the work is at beside the key.
fn note(files: &mut Files<'_>, record: &Record) {
    let (Some((kept, _)), Some(stage)) = (files.read_key(Some(record)), files.seal_stage()) else { return };
    let mut key = key();
    let next = kept.at(stage, &key);
    vault::wipe(&mut key);
    if next.is_none_or(|next| files.keep_key(record, &next).is_err()) {
        serial::write_line("WOLFOS_FILES_ERROR reason=stage_not_saved");
    }
}

/// Begin to seal what whoever is here has, or to open it.
#[inline(never)]
fn begin(files: &mut Files<'_>, record: &Record, on: bool) -> Result<(), &'static str> {
    let stage = if on { Stage::Sealing } else { Stage::Opening };
    if files.seal_kind() == Kind::Open {
        if !on {
            return Ok(());
        }
        let mut new = [0; KEY];
        if !random(&mut new) {
            return Err("this machine has no random numbers");
        }
        let cipher = take(new);
        vault::wipe(&mut new);
        let cipher = cipher.ok_or("this machine has no random numbers")?;
        // On the disk before anything needs it.
        if let Err(why) = keep(files, record, stage) {
            forget(files);
            return Err(why);
        }
        files.give_keys(cipher, false, true);
        return Ok(());
    }
    keep(files, record, stage)?;
    files.turn_to(!on);
    Ok(())
}

/// Do what the desk was asked to do with the files, and tell what came of it.
/// Boot CPU only, between two events.
#[inline(never)]
pub fn step(desk: &mut Desk<'_>) -> Result<(), DeskError> {
    if let Some(on) = desk.to_seal() && let Some(record) = desk.passphrase() {
        let begun = begin(desk.volume_files(), &record, on);
        serial::write_fmt(format_args!("WOLFOS_FILES_TURN on={} begun={}\n", u8::from(on), u8::from(begun.is_ok())));
        if let Err(why) = begun {
            desk.notify(why.as_bytes())?;
        }
    }
    let Some((opening, came)) = desk.volume_files().sealing_ended() else { return Ok(()) };
    let left = came.as_ref().map_or(0, |&left| left);
    serial::write_fmt(format_args!("WOLFOS_FILES_TURNED opening={} done={} left={left}\n", u8::from(opening), u8::from(came.is_ok())));
    let Some(record) = desk.passphrase() else { return Ok(()) };
    let files = desk.volume_files();
    let said: &[u8] = match (came, opening) {
        (Ok(0), false) => {
            note(files, &record);
            b"Your files are sealed: only your passphrase opens them"
        }
        (Ok(0), true) => {
            files.take_keys();
            forget(files);
            files.drop_keys();
            b"Your files are open: whoever has the disk reads them"
        }
        (Ok(_), _) => b"Some files are as they were: `vault files` says how many",
        (Err(_), _) => b"The disk stopped the work on your files; it goes on at the next start",
    };
    desk.notify(said)
}

fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::Open => "open",
        Kind::Locked => "locked",
        Kind::Sealed => "sealed",
        Kind::Turning { .. } => "turning",
        Kind::Erasing(_) => "erasing",
    }
}
