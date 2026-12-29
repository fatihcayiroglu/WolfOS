//! WolfVault's work in the kernel (ADR-0524): Argon2id over frames taken for
//! it, a few blocks at a time so that the desktop goes on, X25519, and the
//! part of a key that is in the machine's TPM (ADR-0525).

use curve25519_dalek::MontgomeryPoint;
use wolfos_model::argon2id::{Argon2id, Block, Memory, WORDS};
use wolfos_model::tpm_seal::{Outcome, SEALED, Sealed};
use wolfos_model::vault::{self, KEY, LONGEST, Record, SALT, Verdict};

use crate::desktop_session::random;
use crate::terminal_window::desk::{Desk, DeskError};
use crate::{pmm, serial, tpm_desk, user_app};

const FRAME: u64 = 4096;
/// Blocks in a run of frames that lie together: 1 MiB, which is found where
/// a record's whole memory in one piece might not be.
const RUN: u32 = 1024;
const RUN_FRAMES: usize = (RUN as u64 * 1024 / FRAME) as usize;
/// The most a record may ask for, as `Record::decode` has it.
const RUNS: usize = 256;
/// Ticks one turn may take.
const TURN: u64 = 2;
const STEP: u32 = 512;

/// Frames, seen through the HHDM.
struct Frames {
    hhdm: u64,
    runs: [u64; RUNS],
    count: usize,
}

impl Frames {
    /// Take the memory for so many blocks.
    fn take(&mut self, hhdm: u64, blocks: u32) -> bool {
        self.hhdm = hhdm;
        let wanted = blocks.div_ceil(RUN) as usize;
        while self.count < wanted {
            let Some(run) = (self.count < RUNS).then(|| pmm::allocate_run(RUN_FRAMES)).flatten() else {
                self.give_back();
                return false;
            };
            self.runs[self.count] = run;
            self.count += 1;
        }
        true
    }

    fn block(&self, at: u32) -> *mut Block {
        assert!(((at / RUN) as usize) < self.count);
        (self.hhdm + self.runs[(at / RUN) as usize] + u64::from(at % RUN) * size_of::<Block>() as u64) as *mut Block
    }

    /// Overwritten first: what is in it would spare somebody the work.
    fn give_back(&mut self) {
        for &run in &self.runs[..self.count] {
            // SAFETY: frames taken by `take`, mapped by the HHDM, nobody else's.
            let words = unsafe { core::slice::from_raw_parts_mut((self.hhdm + run) as *mut u64, RUN as usize * WORDS) };
            vault::wipe_words(words);
            for n in 0..RUN_FRAMES as u64 {
                if pmm::free_frame(run + n * FRAME).is_err() {
                    serial::write_line("WOLFOS_VAULT_ERROR reason=frame_not_returned");
                }
            }
        }
        self.count = 0;
    }
}

impl Memory for Frames {
    fn read(&self, at: u32, out: &mut Block) {
        // SAFETY: `block` saw that it is in a run of ours.
        unsafe { out.copy_from_slice(&*self.block(at)) }
    }
    fn write(&mut self, at: u32, block: &Block) {
        // SAFETY: as above, and nothing refers to it.
        unsafe { self.block(at).write(*block) }
    }
}

/// The passphrase being tried.
struct Trying {
    work: Argon2id,
    frames: Frames,
    /// What comes of it, but for the public key; none while nothing is tried.
    made: Option<Record>,
    /// What the passphrase gave, while the TPM is asked for its part.
    phrase: Option<[u8; KEY]>,
    /// The TPM's part, if it is a new one.
    part: [u8; KEY],
}
static mut TRYING: Trying = Trying {
    work: Argon2id::idle(), frames: Frames { hhdm: 0, runs: [0; RUNS], count: 0 }, made: None, phrase: None, part: [0; KEY],
};
/// The private key for the machine that hibernated, from the passphrase that
/// was right until it was read.
static mut PRIVATE: [u8; KEY] = [0; KEY];

/// Do a little of what the desk wants tried. Boot CPU only, between two events.
#[inline(never)]
pub fn step(desk: &mut Desk<'_>, hhdm: u64) -> Result<(), DeskError> {
    // SAFETY: boot CPU only; nothing below comes back here.
    let trying = unsafe { &mut *(&raw mut TRYING) };
    let Some(made) = trying.made else {
        return match desk.to_try().map(|wanted| begin(trying, hhdm, &wanted)) {
            Some(Err(why)) => desk.not_tried(why),
            Some(Ok(())) | None => Ok(()),
        };
    };
    let private = match &mut trying.phrase {
        Some(phrase) => {
            let Some(out) = tpm_desk::step() else { return Ok(()) };
            let key = with_chip(desk, &made, phrase, &mut trying.part, out);
            vault::wipe(phrase);
            trying.phrase = None;
            key
        }
        None => {
            let until = user_app::ticks() + TURN;
            while !trying.work.step(STEP, &mut trying.frames) {
                if user_app::ticks() >= until {
                    return Ok(());
                }
            }
            let mut phrase = [0; KEY];
            trying.work.finish(&mut phrase);
            trying.frames.give_back();
            if made.chip {
                let begun = ask_chip(desk, &made, &phrase, &mut trying.part);
                trying.phrase = begun.is_ok().then_some(phrase);
                vault::wipe(&mut phrase);
                match begun {
                    Ok(()) => return Ok(()),
                    Err(why) => Err(why),
                }
            } else {
                Ok(phrase)
            }
        }
    };
    trying.made = None;
    let made = match private {
        Ok(mut private) => {
            let public = MontgomeryPoint::mul_base_clamped(private).to_bytes();
            if desk.comes_back() {
                // SAFETY: as above.
                unsafe { *(&raw mut PRIVATE) = private };
            }
            vault::wipe(&mut private);
            Record { public, ..made }
        }
        // Nobody's key.
        Err(tpm_desk::WRONG) => made,
        Err(why) => {
            serial::write_fmt(format_args!("WOLFOS_VAULT_NOT_TRIED reason={why}\n"));
            return desk.not_tried(why);
        }
    };
    settle(desk, made)
}

/// Tell the desk what came of it, and leave no sealed part behind that is
/// nobody's.
#[inline(never)]
fn settle(desk: &mut Desk<'_>, made: Record) -> Result<(), DeskError> {
    let (purpose, before) = (desk.asks_for(), desk.passphrase());
    let tried = desk.tried(made)?;
    if let (Verdict::Keep(_) | Verdict::Remove, Some(before)) = (tried, before.filter(|record| record.chip))
        && let Err(why) = desk.volume_files().remove(part_name(&before).as_str())
    {
        serial::write_fmt(format_args!("WOLFOS_VAULT_ERROR reason=old_part_not_removed why={why:?}\n"));
    }
    let chip = u8::from(made.chip);
    serial::write_fmt(format_args!("WOLFOS_VAULT purpose={} result={} tpm={chip}\n", purpose.map_or("none", |purpose| purpose.name()), tried.name()));
    Ok(())
}

/// The file with what the TPM sealed for `record`: another passphrase has
/// another one, so that either is whole whenever the power goes.
fn part_name(record: &Record) -> Name {
    let mut name = *b"vault-00000000.tpm";
    for (pair, byte) in name[6..14].as_chunks_mut::<2>().0.iter_mut().zip(record.salt) {
        *pair = [byte >> 4, byte & 15].map(|digit| b"0123456789abcdef"[usize::from(digit)]);
    }
    Name(name)
}
struct Name([u8; 18]);
impl Name {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0).unwrap_or("")
    }
}

/// Begin with the TPM: have it seal a new part, or ask for the one there is.
#[inline(never)]
fn ask_chip(desk: &mut Desk<'_>, made: &Record, phrase: &[u8; KEY], part: &mut [u8; KEY]) -> Result<(), &'static str> {
    let mut password = vault::chip_password(phrase).ok_or("the passphrase cannot be used")?;
    let begun = if is_new(desk) {
        if random(part) { Ok(tpm_desk::seal(&password, part)) } else { Err("this machine has no random numbers") }
    } else {
        let mut bytes = [0; SEALED];
        let len = desk.volume_files().read_file(part_name(made).as_str(), &mut bytes);
        let sealed = len.ok().and_then(|len| Sealed::read(bytes.get(..len)?));
        sealed.map(|sealed| tpm_desk::open(&password, sealed)).ok_or("the file with the TPM's part of the key is gone or damaged")
    };
    vault::wipe(&mut password);
    begun
}

/// Whether a new passphrase is being chosen.
fn is_new(desk: &Desk<'_>) -> bool {
    desk.to_try().is_some_and(|work| work.known.is_none())
}

/// The private key, of what the passphrase gave and what came of asking the
/// TPM. A new part is on the disk before anything needs it.
#[inline(never)]
fn with_chip(desk: &mut Desk<'_>, made: &Record, phrase: &[u8; KEY], part: &mut [u8; KEY], out: Result<Outcome, &'static str>) -> Result<[u8; KEY], &'static str> {
    let mut part = core::mem::take(part);
    match out? {
        Outcome::Secret(secret) => part = secret,
        Outcome::Sealed(sealed) => {
            let files = desk.volume_files();
            files.write_file(part_name(made).as_str(), sealed.bytes()).map_err(|_| "the TPM's part of the key could not be saved")?;
        }
    }
    let key = vault::joined(phrase, &part);
    vault::wipe(&mut part);
    key.ok_or("the passphrase cannot be used")
}

fn begin(trying: &mut Trying, hhdm: u64, wanted: &vault::Work<'_>) -> Result<(), &'static str> {
    let (cost, salt) = match wanted.known {
        Some(known) => known,
        None => {
            let mut salt = [0; SALT];
            if !random(&mut salt) {
                return Err("this machine has no random numbers");
            }
            (Record::cost(pmm::statistics().total_frames as u64 * FRAME >> 20), salt)
        }
    };
    if wanted.chip && !tpm_desk::there() {
        return Err("the TPM with a part of the key is not in this machine");
    }
    if !trying.frames.take(hhdm, cost.blocks) {
        return Err("not enough free memory to try it");
    }
    debug_assert!(wanted.phrase.len() <= LONGEST);
    if !trying.work.begin(wanted.phrase, &salt, KEY as u32, cost, &mut trying.frames) {
        trying.frames.give_back();
        return Err("the passphrase's record is damaged");
    }
    trying.made = Some(Record { cost, salt, public: [0; KEY], chip: wanted.chip });
    Ok(())
}

/// A key made for one time: its public half, and the secret it shares with
/// who knows the passphrase of `record`. Its private half is gone after this.
#[cfg(protected_desktop)]
pub fn share(record: &Record) -> Result<([u8; KEY], [u8; KEY]), &'static str> {
    let mut once = [0; KEY];
    if !random(&mut once) {
        return Err("no_random_numbers");
    }
    let public = MontgomeryPoint::mul_base_clamped(once).to_bytes();
    let shared = MontgomeryPoint(record.public).mul_clamped(once).to_bytes();
    vault::wipe(&mut once);
    Ok((public, shared))
}

/// The same secret from the other side, with the passphrase that was typed.
/// That is forgotten.
#[cfg(protected_desktop)]
pub fn shared(once: [u8; KEY]) -> [u8; KEY] {
    // SAFETY: boot CPU only; no reference is held.
    let private = unsafe { &mut *(&raw mut PRIVATE) };
    let shared = MontgomeryPoint(once).mul_clamped(*private).to_bytes();
    vault::wipe(private);
    shared
}
