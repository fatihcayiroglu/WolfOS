//! The desktop's persistent disk: the queue of `write_behind` between WolfFS
//! and one driver (ADR-0471). The disk is the legacy IDE one, which stays for
//! good, or an NVMe or AHCI disk behind the VT-d unit, whose driver lends it
//! until `halt` (ADR-0434).

use crate::serial;
use crate::user_app;
use crate::wolffs::{Disk, IoError, Progress, Spans, BY_CHECK};
use wolfos_model::write_behind::{self, Behind};
pub(crate) use wolfos_model::write_behind::Drive;
#[cfg(any(nvme_desktop, ahci_desktop))]
pub(crate) use wolfos_model::write_behind::{Command, Failure, LANES};

/// The block size WolfFiles works with.
pub(crate) const BLOCK: usize = crate::wolf_files::BLOCK;
const _: () = assert!(BLOCK == write_behind::BLOCK);

/// What may wait for the disk: the largest file a program writes (4 MiB), and
/// what its transaction and small ones beside it take.
const WAITING: usize = 9216;
/// Pages kept of what was read: the largest file a program reads (4 MiB) and
/// some more.
const KEPT: usize = 1152;
/// How long a flush is waited for, in ticks. Well within what a sound or the
/// eye bridges, and longer than most disks take.
const PATIENCE: u64 = 2;
/// After a wait nobody waits again for this many times as long: programs'
/// calls, sound's above all, are answered between (ADR-0483).
const REST: u64 = 4;
/// Looks at a command before the desktop goes on without it.
const LOOKS: u32 = 20_000;

struct State {
    /// Set only while the driver is lent.
    drive: Option<*mut dyn Drive>,
    queue: Behind<WAITING, KEPT>,
    said: bool,
    shown: bool,
    /// Something was not ready, and whoever asked asks again.
    wanted: bool,
    /// As `want` said.
    more: bool,
    /// How far it was when `wanted` was last asked.
    progress: Progress,
    /// How many commands had ended when `wanted` was last asked.
    seen: u64,
    /// The disk took longer than `PATIENCE` last time: nobody waits for it
    /// again before it has brought something in time.
    slow: bool,
    /// Who was last told to wait, how many commands had ended, and the tick.
    unready: (u64, u64, u64),
    /// The cycle from which on somebody may wait again.
    rest: u64,
    /// The same for looks at a disk that brought nothing.
    idle: u64,
    held: Held,
}

/// How long the desktop waited for the disk, in cycles.
struct Held {
    /// Since it last looked at the keyboard.
    round: u64,
    longest: u64,
    total: u64,
    /// Cycles and ticks when it first did.
    from: Option<(u64, u64)>,
}

impl Held {
    /// The desktop looks at the keyboard. What came before the first time was
    /// starting it.
    fn next(&mut self) {
        let round = core::mem::take(&mut self.round);
        if self.from.is_none() {
            self.from = Some((cycles(), user_app::ticks()));
        } else {
            self.longest = self.longest.max(round);
            self.total += round;
        }
    }

    /// The longest and the sum, in milliseconds.
    fn ms(&self) -> (u64, u64) {
        let Some((cycle, tick)) = self.from else { return (0, 0) };
        let ms = (user_app::ticks() - tick) * 1000 / u64::from(user_app::TICK_HZ);
        let ms_of = |count: u64| (u128::from(count) * u128::from(ms) / u128::from((cycles() - cycle).max(1))) as u64;
        (ms_of(self.longest), ms_of(self.total))
    }
}

/// The processor's time-stamp counter.
fn cycles() -> u64 {
    // SAFETY: reading it has no effect.
    unsafe { core::arch::x86_64::_rdtsc() }
}

static mut STATE: State = State {
    drive: None, queue: Behind::NEW, said: false, shown: false, wanted: false, more: false,
    progress: Progress { given: 0, kept: 0, failed: false }, seen: 0, slow: false, unready: (0, 0, 0), rest: 0, idle: 0,
    held: Held { round: 0, longest: 0, total: 0, from: None },
};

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

/// `state`, for what the desktop waits for.
fn held<R>(what: impl FnOnce(&mut Behind<WAITING, KEPT>, &mut dyn Drive) -> R) -> Option<R> {
    let from = cycles();
    let result = state(what);
    // SAFETY: as in `state`, which is done.
    unsafe { STATE.held.round += cycles() - from };
    result
}

/// `held` for what may wait `PATIENCE` ticks: `what` gets the tick until which
/// it does. That is now where it is not its turn.
fn patient<R>(what: impl FnOnce(&mut Behind<WAITING, KEPT>, &mut dyn Drive, u64) -> R) -> Option<R> {
    let from = cycles();
    // SAFETY: boot CPU only, as in `state`.
    let (slow, rest) = unsafe { (STATE.slow, STATE.rest) };
    let until = user_app::ticks() + if slow || from < rest { 0 } else { PATIENCE };
    let result = held(|queue, drive| what(queue, drive, until));
    let now = cycles();
    // SAFETY: as above.
    unsafe { STATE.rest = rest.max(now + REST * (now - from)) };
    result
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
        held(|queue, drive| queue.read(drive, lba, block)).and_then(Result::ok).ok_or(IoError)
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        held(|queue, drive| queue.write(drive, lba, block)).and_then(Result::ok).ok_or(IoError)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        patient(|queue, drive, until| queue.flush(drive, || user_app::ticks() < until)).and_then(Result::ok).ok_or(IoError)
    }
    fn progress(&self) -> Progress {
        // Where the driver is gone nothing more is kept.
        state(|queue, _| queue.progress()).unwrap_or(Progress { given: 1, kept: 0, failed: true })
    }
    fn ready(&mut self, who: u64, room: usize, spans: &Spans<'_>) -> bool {
        if who == BY_CHECK {
            // It has all the time there is.
            let ready = held(|queue, drive| queue.fetch(drive, who, spans)).unwrap_or(true);
            // SAFETY: boot CPU only, as in `state`.
            unsafe { STATE.wanted |= !ready };
            return ready;
        }
        // SAFETY: boot CPU only, as in `state`. Until the disk has done
        // something the answer is most likely the same: programs ask in every
        // round, and once a tick is enough.
        let now = || unsafe { (who, (*(&raw const STATE.queue)).counts().ended(), user_app::ticks()) };
        if unsafe { STATE.unready } == now() {
            unsafe { STATE.wanted = true };
            return false;
        }
        let mut tried = false;
        let ready = patient(|queue, drive, until| loop {
            if queue.fits(room) && queue.fetch(drive, who, spans) {
                break true;
            }
            if user_app::ticks() >= until {
                break false;
            }
            tried = true;
            queue.step(drive);
            drive.waiting();
        });
        // Without a disk whoever reads is told.
        let ready = ready.unwrap_or(true);
        // SAFETY: boot CPU only, as in `state`.
        unsafe {
            // Only one that was waited for tells how fast the disk is.
            STATE.slow = !ready && (tried || STATE.slow);
            STATE.wanted |= !ready;
            STATE.unready = if ready { (0, 0, 0) } else { now() };
        }
        ready
    }
    fn settle(&mut self) -> Result<(), IoError> {
        // Whoever asks wants to know what the disk itself has.
        held(|queue, drive| {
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

/// Give the disk what waits for it, for a tick at most. Whether it was at work
/// to the end, and there is more.
pub(crate) fn carry_on() -> bool {
    // SAFETY: boot CPU only, as in `state`.
    unsafe { (*(&raw mut STATE.held)).next() };
    let until = user_app::ticks() + 1;
    // SAFETY: as above.
    let rest = unsafe { STATE.idle };
    // One look, where it is not its turn to wait.
    let most = if cycles() < rest { 1 } else { LOOKS };
    let waited = held(|queue, drive| {
        let (mut looks, mut last) = (0, cycles());
        while queue.busy() && looks < most && user_app::ticks() < until {
            looks += 1;
            if queue.step(drive) {
                (looks, last) = (0, cycles());
            }
            core::hint::spin_loop();
        }
        // Since the disk last did something.
        if looks == 0 { (0, queue.busy()) } else { (cycles() - last, false) }
    });
    let (waited, more) = waited.unwrap_or((0, false));
    // SAFETY: as above.
    unsafe { STATE.idle = rest.max(cycles() + REST * waited) };
    more
}

/// Whether the disk is at work, or something waits for it.
pub(crate) fn busy() -> bool {
    state(|queue, _| queue.busy()) == Some(true)
}

/// Whether the disk has kept a change, or failed, or done something somebody
/// waits for, since this was last asked: worth asking it again.
pub(crate) fn wanted() -> bool {
    // SAFETY: boot CPU only, as in `state`.
    let state = unsafe { &mut *(&raw mut STATE) };
    let progress = state.queue.progress();
    if core::mem::take(&mut state.more) || progress != core::mem::replace(&mut state.progress, progress) {
        return true;
    }
    let ended = state.queue.counts().ended();
    state.wanted && ended != core::mem::replace(&mut state.seen, ended) && core::mem::take(&mut state.wanted)
}

/// Whoever waits for the disk has more to do at once.
pub(crate) fn want() {
    // SAFETY: boot CPU only, as in `state`.
    unsafe { STATE.more = true };
}

/// Wait until nothing waits any more: the machine is about to stop.
pub(crate) fn settle() {
    // SAFETY: boot CPU only, as in `state`.
    let (longest, total) = unsafe { (*(&raw const STATE.held)).ms() };
    if let Some(counts) = state(|queue, drive| {
        let _ = queue.settle(drive);
        queue.counts()
    }) {
        serial::write_fmt(format_args!(
            "WOLFOS_DISK_QUEUE writes={} flushes={} promised={} deepest={} reads={} at_once={} held_ms={longest} held_total_ms={total}\n",
            counts.writes, counts.flushes, counts.promised, counts.deepest, counts.reads, counts.at_once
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
        "WOLFOS_DISK_DESKTOP_OK reads={} writes={} through={} flushes={} refused={} cancelled={}\n",
        counts.reads, counts.writes, counts.through, counts.flushes, counts.refused, counts.cancelled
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
