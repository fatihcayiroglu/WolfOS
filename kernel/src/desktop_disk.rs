//! The desktop's persistent disk: the queue of `write_behind` between WolfFS
//! and one driver (ADR-0471). The disk is the legacy IDE one, which stays for
//! good, or an NVMe or AHCI disk behind the VT-d unit, whose driver lends it
//! until `halt` (ADR-0434).

use crate::serial;
use crate::user_app;
use crate::wolffs::{Disk, IoError};
use wolfos_model::write_behind::{self, Behind};
pub(crate) use wolfos_model::write_behind::Drive;
#[cfg(any(nvme_desktop, ahci_desktop))]
pub(crate) use wolfos_model::write_behind::Failure;

/// The block size WolfFiles works with.
pub(crate) const BLOCK: usize = crate::wolf_files::BLOCK;
const _: () = assert!(BLOCK == write_behind::BLOCK);

/// What may wait for the disk: 4 MiB, the largest file.
const WAITING: usize = 8192;
/// Pages kept of what was read: 1 MiB.
const KEPT: usize = 256;
/// How long a flush is waited for, in ticks. Well within what a sound or the
/// eye bridges, and longer than most disks take.
const PATIENCE: u64 = 2;
/// How long the disk is waited for before the desktop goes on without it, in
/// clocks of the PIT: 0.1 ms, in which a fast one is done with a command, and
/// 1 ms with everything it gets done meanwhile. Programs have to wait as long.
const GRACE: u64 = 119;
const TURN: u64 = 1193;

struct State {
    /// Set only while the driver is lent.
    drive: Option<*mut dyn Drive>,
    queue: Behind<WAITING, KEPT>,
    said: bool,
    shown: bool,
}

static mut STATE: State = State { drive: None, queue: Behind::NEW, said: false, shown: false };

/// Boot CPU only, and never from inside a wait for the disk: `waiting` serves
/// audio calls, none of which comes here.
fn state<R>(what: impl FnOnce(&mut Behind<WAITING, KEPT>, &mut dyn Drive) -> R) -> Option<R> {
    // SAFETY: as above, so this is the only reference.
    let state = unsafe { &mut *(&raw mut STATE) };
    // SAFETY: whoever lent the driver does not use it while this is set.
    let result = what(&mut state.queue, unsafe { &mut *state.drive? });
    if let Some(why) = state.queue.ended() && !state.said {
        state.said = true;
        serial::write_fmt(format_args!("WOLFOS_DISK_FAILED reason={why}\n"));
        crate::device_watch::note(wolfos_model::usb_ledger::What::Disk, why);
    }
    Some(result)
}

/// The disk as WolfFS sees it.
struct Lent;

static mut LENT: Lent = Lent;

impl Disk for Lent {
    fn block_size(&self) -> usize {
        BLOCK
    }
    fn blocks(&self) -> u64 {
        state(|_, drive| drive.blocks()).unwrap_or(0)
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        state(|queue, drive| queue.read(drive, lba, block)).and_then(Result::ok).ok_or(IoError)
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        state(|queue, drive| queue.write(drive, lba, block)).and_then(Result::ok).ok_or(IoError)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        let until = user_app::ticks() + PATIENCE;
        state(|queue, drive| queue.flush(drive, || user_app::ticks() < until)).and_then(Result::ok).ok_or(IoError)
    }
    fn settle(&mut self) -> Result<(), IoError> {
        // Whoever asks wants to know what the disk itself has.
        state(|queue, drive| {
            let settled = queue.settle(drive);
            queue.forget();
            settled
        }).and_then(Result::ok).ok_or(IoError)
    }
}

/// `drive` as the desktop's disk for good. Boot CPU only, once.
pub(crate) fn lend(drive: &'static mut dyn Drive) -> &'static mut dyn Disk {
    // SAFETY: boot CPU only, before the desktop uses the disk.
    unsafe {
        STATE.drive = Some(drive);
        &mut *(&raw mut LENT)
    }
}

/// Give the disk what waits for it, for a moment. Whether there is more that it
/// would take at once.
pub(crate) fn carry_on() -> bool {
    state(|queue, drive| {
        let mut clock = crate::legacy_pit::Elapsed::new(user_app::TICK_HZ);
        let mut moved = 0;
        while queue.busy() {
            let now = clock.clocks();
            if now >= TURN {
                return true;
            }
            if queue.step(drive) {
                moved = now;
            } else if now >= moved + GRACE {
                return false;
            }
            core::hint::spin_loop();
        }
        false
    }) == Some(true)
}

/// Whether something still has to go to the disk.
pub(crate) fn busy() -> bool {
    state(|queue, _| queue.busy()) == Some(true)
}

/// Wait until nothing waits any more: the machine is about to stop.
pub(crate) fn settle() {
    if let Some(counts) = state(|queue, drive| {
        let _ = queue.settle(drive);
        queue.counts()
    }) {
        serial::write_fmt(format_args!(
            "WOLFOS_DISK_QUEUE writes={} flushes={} promised={} deepest={}\n",
            counts.writes, counts.flushes, counts.promised, counts.deepest
        ));
    }
}

/// Use the disk no more, for `why`: what is on it may not be what the volume
/// in memory was read from.
#[cfg(protected_desktop)]
pub(crate) fn give_up(why: &'static str) {
    // SAFETY: boot CPU only, as in `state`.
    let state = unsafe { &mut *(&raw mut STATE) };
    state.queue.give_up(why);
    if !state.said {
        state.said = true;
        serial::write_fmt(format_args!("WOLFOS_DISK_FAILED reason={why}\n"));
        crate::device_watch::note(wolfos_model::usb_ledger::What::Disk, why);
    }
}

/// Whether writing has ended since this was last asked.
pub(crate) fn ended() -> bool {
    // SAFETY: boot CPU only, as in `state`.
    let state = unsafe { &mut *(&raw mut STATE) };
    let news = state.said && !state.shown;
    state.shown |= news;
    news
}

/// `desktop`, which runs until `halt`, with `drive` as its persistent disk.
/// Boot CPU only, one disk at a time.
#[cfg(any(nvme_desktop, ahci_desktop))]
pub(crate) fn run(
    bus: &str,
    drive: &mut dyn Drive,
    desktop: impl FnOnce(&'static mut dyn Disk) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let blocks = drive.blocks();
    serial::write_fmt(format_args!("WOLFOS_DISK_FOUND bus={bus} sectors={blocks} dma=1\n"));
    // SAFETY: only the lifetime changes. The pointer is taken back below,
    // before the borrow ends, and `state` alone uses it.
    let drive = unsafe { &mut *core::mem::transmute::<*mut (dyn Drive + '_), *mut (dyn Drive + 'static)>(drive) };
    let ran = desktop(lend(drive));
    // `halt` has done so already, unless the desktop never came up.
    state(|queue, drive| queue.settle(drive));
    // SAFETY: as in `state`; the desktop has returned and touches no file again.
    let state = unsafe { &mut *(&raw mut STATE) };
    state.drive = None;
    ran?;
    if let Some(why) = state.queue.ended().filter(|_| state.queue.lost()) {
        return Err(why);
    }
    let counts = state.queue.counts();
    serial::write_fmt(format_args!(
        "WOLFOS_DISK_DESKTOP_OK reads={} writes={} flushes={} refused={}\n",
        counts.reads, counts.writes, counts.flushes, counts.refused
    ));
    Ok(())
}

/// The desktop with `drive` as its only device.
#[cfg(all(any(nvme_desktop, ahci_desktop), not(protected_desktop)))]
pub(crate) fn alone(bus: &str, drive: &mut dyn Drive) -> Result<(), &'static str> {
    use wolfos_model::{audio_service, net_service};
    run(bus, drive, |disk| {
        crate::desktop_session::run_prepared(&mut audio_service::NoDevice, &mut net_service::NoDevice, Some(disk))
    })
}
