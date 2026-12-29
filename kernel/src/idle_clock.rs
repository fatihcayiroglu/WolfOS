//! The first processor's sleep past the clock's ticks (ADR-0507).
//!
//! The PIT goes on; its interrupt is held off at the 8259, which remembers
//! one, and this processor's local APIC timer ends the sleep. Boot CPU only.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use wolfos_model::idle_nap::Rate;

use crate::ap_desktop::boot_timer;
use crate::{legacy_pit, user_app};

const MASTER_COMMAND: u16 = 0x20;
const MASTER_DATA: u16 = 0x21;
/// The next read of the command port gives the requests that wait.
const READ_REQUESTS: u8 = 0x0a;
const CLOCK: u8 = 1;
/// The other processors time themselves by the ticks when the desktop starts.
const SETTLED: u64 = 3 * user_app::TICK_HZ as u64;
const DIVISOR: u16 = legacy_pit::divisor(user_app::TICK_HZ);

/// How fast the local APIC's timer is; `Err` once it proved to be of no use.
static mut RATE: Option<Result<Rate, ()>> = None;
/// Tick and HPET milliseconds at the first such sleep.
static mut FIRST: (u64, u64) = (0, 0);
/// Sleeps past ticks, and the ticks they passed.
static NAPS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

fn outb(port: u16, value: u8) {
    // SAFETY: the 8259's ports, which `ps2_irq` set up for the desktop.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) }
}

fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: as in `outb`; reading changes nothing.
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags)) }
    value
}

/// Measure the local APIC's timer by the PIT, for 5 ms.
#[inline(never)]
fn measure() -> Result<Rate, ()> {
    const CLOCKS: u64 = 5966;
    const SPINS: u32 = 10_000_000;
    boot_timer::start(u32::MAX, false).ok_or(())?;
    let mut clock = legacy_pit::Elapsed::new(user_app::TICK_HZ);
    let mut clocks = 0;
    for _ in 0..SPINS {
        clocks = clock.clocks();
        if clocks >= CLOCKS {
            break;
        }
    }
    let counts = u32::MAX - boot_timer::left();
    boot_timer::stop();
    Rate::new(counts, clocks).ok_or(())
}

/// Where the PIT and the local APIC's timer stand at one moment: read again if
/// something, such as a virtual machine's host, came between.
fn both() -> (u16, u32) {
    let mut best = (0, 0, u32::MAX);
    for _ in 0..4 {
        let first = boot_timer::left();
        let count = legacy_pit::count();
        let last = boot_timer::left();
        if first.saturating_sub(last) < best.2 {
            best = (count, last + first.saturating_sub(last) / 2, first.saturating_sub(last));
        }
    }
    (best.0, best.1)
}

/// Sleep until an interrupt, at the latest shortly after tick `until`. True if
/// it slept past ticks; else nothing happened. Interrupts are off before and
/// on after.
#[inline(never)]
pub fn nap(until: u64) -> bool {
    let now = user_app::ticks();
    if now < SETTLED || !crate::cpu_speed::timer_goes_on() {
        return false;
    }
    // SAFETY: boot CPU only.
    let rate = unsafe { &mut *(&raw mut RATE) };
    if rate.is_none() {
        *rate = Some(measure());
        // SAFETY: boot CPU only.
        unsafe { FIRST = (user_app::ticks(), hpet_ms().unwrap_or(0)) };
    }
    let Some(Ok(rate)) = rate else { return false };
    let first = legacy_pit::count();
    let mask = inb(MASTER_DATA);
    outb(MASTER_DATA, mask | CLOCK);
    outb(MASTER_COMMAND, READ_REQUESTS);
    let waits = inb(MASTER_COMMAND) & CLOCK != 0;
    let before = legacy_pit::count();
    // A tick that waits already, or came just now, is taken first.
    let alarm = if waits || before > first { None } else { rate.alarm(until.saturating_sub(now), before, DIVISOR) };
    if alarm.and_then(|counts| boot_timer::start(counts, true)).is_none() {
        outb(MASTER_DATA, mask);
        return false;
    }
    let (start, began) = both();
    crate::cpu_speed::sleep();
    x86_64::instructions::interrupts::disable();
    let (after, ended) = both();
    boot_timer::stop();
    let counts = began.saturating_sub(ended);
    let mut passed = rate.passed(counts, start, after, DIVISOR);
    rate.refine(counts, passed, start, after, DIVISOR);
    if start > before {
        // One ended while the alarm was set.
        passed += 1;
    }
    // One waits at the controller, and is counted when it is taken.
    outb(MASTER_DATA, mask);
    if passed > 0 && legacy_pit::count() > after {
        // It ended another one that the controller could not remember.
        passed += 1;
    }
    let skipped = passed.saturating_sub(1);
    user_app::skip_ticks(skipped);
    NAPS.fetch_add(1, Ordering::Relaxed);
    SKIPPED.fetch_add(skipped, Ordering::Relaxed);
    x86_64::instructions::interrupts::enable();
    true
}

/// What the sleeps came to, for the log: how many there were, the ticks they
/// passed, and the ticks and the milliseconds by the HPET since the first.
#[inline(never)]
pub fn report() {
    // SAFETY: boot CPU only.
    let (tick, ms) = unsafe { *(&raw const FIRST) };
    let since = |now: Option<u64>| now.filter(|_| ms != 0).map_or(0, |now| now.saturating_sub(ms));
    crate::serial::write_fmt(format_args!(
        "WOLFOS_IDLE_CLOCK naps={} slept_past={} ticks={} ms={}\n",
        NAPS.load(Ordering::Relaxed), SKIPPED.load(Ordering::Relaxed),
        if ms == 0 { 0 } else { user_app::ticks() - tick }, since(hpet_ms()),
    ));
}

/// Milliseconds by the HPET, which only the desktops with a network look for.
fn hpet_ms() -> Option<u64> {
    #[cfg(net_stack)]
    return crate::hpet_clock::now_ms();
    #[cfg(not(net_stack))]
    None
}
