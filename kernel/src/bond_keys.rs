//! The Bluetooth devices of whoever is here, over a restart (ADR-0549): the
//! file beside their passphrase, and its key while they are here.

use wolfos_model::bond_seal::{self, BYTES, NONCE};
use wolfos_model::vault::{self, FileName, KEY, Record};

use crate::desktop_session::random;
use crate::serial;
use crate::terminal_window::desk::{Desk, DeskError};
use crate::usb_host::bluetooth::ask_known;
use crate::wolf_files::Files;

/// The key of whoever is here, and the passphrase it comes from.
struct Keeper {
    key: [u8; KEY],
    record: Option<Record>,
}
static mut KEEPER: Keeper = Keeper { key: [0; KEY], record: None };

fn keeper() -> &'static mut Keeper {
    // SAFETY: boot CPU only, between two events; every caller is in this file
    // and is done with it before it calls another.
    unsafe { &mut *(&raw mut KEEPER) }
}

/// The file for the passphrase of `record`.
pub fn file(record: &Record) -> FileName {
    record.file(*b"blu")
}

/// Whether devices are kept now.
pub fn keeps() -> bool {
    keeper().record.is_some()
}

/// Whoever was here is gone, or has no passphrase any more. Their devices
/// work until the restart, as the next one has to type.
pub fn forget() {
    let keeper = keeper();
    vault::wipe(&mut keeper.key);
    if keeper.record.take().is_some() {
        ask_known(|devices| devices.leave_all());
    }
}

/// The passphrase of `record` was right: its private half opens the devices
/// that were kept.
#[inline(never)]
pub fn open(files: &mut Files<'_>, record: &Record, private: &[u8; KEY]) {
    // The desktop was only locked.
    if keeper().record.is_some_and(|there| there.public == record.public) {
        return;
    }
    let Some(key) = bond_seal::key(private) else { return };
    *keeper() = Keeper { key, record: Some(*record) };
    let name = file(record);
    if !files.exists(name.as_str()) {
        return;
    }
    let mut bytes = [0; BYTES];
    let kept = if files.read_file(name.as_str(), &mut bytes) == Ok(BYTES) { bond_seal::open(&key, &bytes) } else { None };
    match kept {
        Some(kept) => {
            ask_known(|devices| devices.take_back(&kept));
            serial::write_fmt(format_args!("WOLFOS_BLUETOOTH_KEPT opened={}\n", kept.iter().flatten().count()));
        }
        // Not used: somebody may have put it there.
        None => serial::write_line("WOLFOS_BLUETOOTH_KEPT_ERROR reason=file_damaged"),
    }
}

/// `record` is the new passphrase; the file for the one before goes with it.
#[inline(never)]
pub fn rewrap(files: &mut Files<'_>, record: &Record, private: &[u8; KEY]) {
    let Some(key) = bond_seal::key(private) else { return };
    *keeper() = Keeper { key, record: Some(*record) };
    save(files);
}

/// Write the file anew. False if it is not on the disk.
#[inline(never)]
fn save(files: &mut Files<'_>) -> bool {
    let Keeper { key, record: Some(record) } = keeper() else { return true };
    let (name, mut nonce) = (file(record), [0; NONCE]);
    let Some((count, sealed)) = random(&mut nonce)
        .then(|| ask_known(|devices| (devices.kept().count(), bond_seal::seal(key, nonce, devices.kept()))))
        .flatten()
    else {
        return false;
    };
    let done = match sealed {
        _ if count == 0 && !files.exists(name.as_str()) => true,
        _ if count == 0 => files.remove(name.as_str()).is_ok(),
        Some(sealed) => files.write_file(name.as_str(), &sealed).is_ok(),
        None => false,
    };
    serial::write_fmt(format_args!("WOLFOS_BLUETOOTH_KEPT saved={count} done={}\n", u8::from(done)));
    done
}

/// Keep what was paired or forgotten since the last time.
pub fn step(desk: &mut Desk<'_>) -> Result<(), DeskError> {
    if !keeps() || ask_known(|devices| devices.changed()) != Some(true) || save(desk.volume_files()) {
        return Ok(());
    }
    desk.notify(b"The Bluetooth devices could not be saved: they are known until the restart")
}
