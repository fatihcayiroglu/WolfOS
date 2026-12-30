//! What is left when the kernel stops itself or is cut off (ADR-0526): the
//! last of its log, in memory a restart does not clear; a screen that says
//! what happened; and a restart, unless that has not helped before.

use core::arch::x86_64::__cpuid;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use wolfos_model::kept_log::{End, Last, Log};

use crate::desktop_screens::Frame;
use crate::terminal_render::{CELL_H, CELL_W, glyph};
use crate::user_app::TICK_HZ;
use crate::{legacy_pit, pmm, serial};

const PAGE: usize = 4096;
/// 64 KiB: the header and some 700 lines.
const FRAMES: usize = 16;
/// Where to look for that much memory, always in this order: it has to be the
/// same at the next start. Neither the firmware nor the bootloader puts
/// anything there on the machines tried.
const PLACES: [u64; 5] = [128 << 20, 256 << 20, 96 << 20, 64 << 20, 512 << 20];
/// So many starts in a row that stopped are enough.
const ENOUGH: u32 = 3;
/// Seconds to read the screen.
const READING: u32 = 10;
/// The timer's clocks in one.
const SECOND: u64 = 1_193_182;

struct Kept {
    log: Option<Log<'static>>,
    /// What the last start left, copied, until the desktop has written it to
    /// a file.
    before: Option<(Last, u64)>,
    screen: Option<Frame>,
    hhdm: u64,
}
static mut KEPT: Kept = Kept { log: None, before: None, screen: None, hhdm: 0 };
/// Whoever writes a line; another processor that comes meanwhile is left out.
static WRITES: AtomicBool = AtomicBool::new(false);
static FIRST: AtomicU32 = AtomicU32::new(u32::MAX);

/// The number of the processor this runs on, as the hardware counts.
fn processor() -> u32 {
    __cpuid(1).ebx >> 24
}

/// Begin the log of this start, and keep that of the last one if it did not
/// end in order. Once, as soon as there are frames to be had.
pub fn begin(hhdm: u64) {
    let Some(place) = PLACES.iter().copied().find(|&place| take(place)) else {
        return serial::write_line("WOLFOS_LAST_LOG kept=0");
    };
    // SAFETY: frames of ours for good, mapped by the HHDM, nobody else's.
    let memory = unsafe { core::slice::from_raw_parts_mut((hhdm + place) as *mut u8, FRAMES * PAGE) };
    let last = Last::read(memory);
    let before = last.filter(|last| last.end != End::Ordered).and_then(|last| {
        let copy = pmm::allocate_run(FRAMES)?;
        // SAFETY: as above, until `written`.
        unsafe { core::slice::from_raw_parts_mut((hhdm + copy) as *mut u8, FRAMES * PAGE) }.copy_from_slice(memory);
        Some((last, copy))
    });
    // SAFETY: boot CPU only, before any other runs.
    let kept = unsafe { &mut *(&raw mut KEPT) };
    (kept.hhdm, kept.before) = (hhdm, before);
    kept.log = Log::begin(memory, last, 0);
    FIRST.store(processor(), Ordering::Release);
    serial::write_fmt(format_args!(
        "WOLFOS_LAST_LOG kept=1 at={place:#x} last={} stops={}\n",
        match last.map(|last| last.end) {
            None => "unknown",
            Some(End::Cut) => "cut_off",
            Some(End::Stopped) => "stopped",
            Some(End::Ordered) => "ordered",
        },
        last.map_or(0, |last| last.stops),
    ));
}

fn take(place: u64) -> bool {
    let frame = |n: usize| place + (n * PAGE) as u64;
    let Some(failed) = (0..FRAMES).find(|&n| !pmm::take(frame(n))) else { return true };
    // Those before it were ours for a moment.
    (0..failed).for_each(|n| _ = pmm::free_frame(frame(n)));
    false
}

/// Do something with the log, unless another processor is at it.
fn with(work: impl FnOnce(&mut Log<'static>)) {
    if FIRST.load(Ordering::Acquire) == u32::MAX || WRITES.swap(true, Ordering::Acquire) {
        return;
    }
    // SAFETY: `WRITES` lets one in at a time.
    if let Some(log) = unsafe { &mut (*(&raw mut KEPT)).log } {
        work(log);
    }
    WRITES.store(false, Ordering::Release);
}

/// The serial log says this.
pub fn write(text: &str) {
    with(|log| log.write(text.as_bytes()));
}

/// It ends as the person wants.
pub fn ordered() {
    with(|log| _ = log.end(End::Ordered));
}

/// This start went well: what stops the kernel later is another matter.
pub fn settled() {
    with(Log::settled);
}

/// The first screen's pixels are here now.
pub fn screen(frame: Option<Frame>) {
    // SAFETY: boot CPU only; no reference is held.
    unsafe { (*(&raw mut KEPT)).screen = frame };
}

/// What the last start left, if the desktop has not had it yet: `out` gets
/// its last text. How it ended and how long the text is.
pub fn left(out: &mut [u8]) -> Option<(Last, usize)> {
    // SAFETY: as above; the copy's frames are `begin`'s, and given back here.
    let kept = unsafe { &mut *(&raw mut KEPT) };
    let (last, copy) = kept.before.take()?;
    // SAFETY: as above.
    let len = last.text(unsafe { core::slice::from_raw_parts((kept.hhdm + copy) as *const u8, FRAMES * PAGE) }, out);
    (0..FRAMES).for_each(|n| _ = pmm::free_frame(copy + (n * PAGE) as u64));
    Some((last, len))
}

/// The kernel is about to stop for good. On the first processor, and unless
/// that is as the person wanted, say so on the screen and start again. Comes
/// back if it is not to.
pub fn stop() {
    static STOPS: AtomicBool = AtomicBool::new(false);
    if FIRST.load(Ordering::Acquire) != processor() {
        return;
    }
    x86_64::instructions::interrupts::disable();
    // SAFETY: the first processor only, and it does nothing else any more.
    let kept = unsafe { &mut *(&raw mut KEPT) };
    let Some(log) = &mut kept.log else { return };
    // Something here went wrong too, or the desktop ended before.
    if STOPS.swap(true, Ordering::Relaxed) || log.is_ordered() {
        return;
    }
    // Another processor may have been halfway through a line.
    let stops = log.end(End::Stopped);
    // A kernel on trial restarts by itself, and has its own count.
    let trial = crate::trial::on();
    let again = !trial && stops < ENOUGH;
    serial::write_fmt(format_args!("WOLFOS_STOPPED in_a_row={stops} restarting={}\n", u8::from(again)));
    let screen = kept.screen;
    if let Some(screen) = &screen {
        let mut text = [0; 4096];
        let len = Last::read(log.memory()).map_or(0, |last| last.text(log.memory(), &mut text));
        show(screen, &text[..len], again || trial);
    }
    if again {
        for left in (0..READING).rev() {
            if let Some(screen) = &screen {
                line(screen, 6, LEFT, &[b'0' + left as u8]);
            }
            // By the timer. A round takes a microsecond or more, so that one
            // that does not count holds nothing up for good.
            legacy_pit::set(legacy_pit::MODE2_RATE, legacy_pit::divisor(TICK_HZ));
            let mut clock = legacy_pit::Elapsed::new(TICK_HZ);
            let _ = (0..5_000_000u32).find(|_| clock.clocks() >= SECOND);
        }
        crate::trial::restart();
    }
}

const GROUND: u32 = 0x10_14_1c;
const PLAIN: u32 = 0xd0_d4_dc;
const LEFT: usize = 4;

/// What happened, and the last lines of `log`.
fn show(screen: &Frame, log: &[u8], again: bool) {
    for y in 0..screen.height as usize {
        for x in 0..screen.width as usize {
            // SAFETY: a pixel of the screen that is shown; nobody else draws
            // any more.
            unsafe { screen.pixels.add(y * screen.stride + x).write_volatile(screen.order.put(GROUND)) };
        }
    }
    line(screen, 2, LEFT, b"WolfOS had to stop. What was not saved is lost.");
    line(screen, 3, LEFT, b"The next start keeps what follows in logs/last-stop.txt.");
    line(screen, 5, LEFT, if again { b"It starts again in some seconds:" } else { b"It stopped again and again, and so it waits: switch the machine off." });
    let rows = (screen.height as usize / CELL_H).saturating_sub(10);
    let columns = (screen.width as usize / CELL_W).saturating_sub(2 * LEFT);
    let mut from = log.len();
    for _ in 0..=rows {
        from = log[..from].iter().rposition(|&byte| byte == b'\n').unwrap_or(0);
    }
    for (n, text) in log[from..].split(|&byte| byte == b'\n').filter(|text| !text.is_empty()).take(rows).enumerate() {
        line(screen, 8 + n, LEFT, &text[..text.len().min(columns)]);
    }
}

fn line(screen: &Frame, row: usize, column: usize, text: &[u8]) {
    for (n, &byte) in text.iter().enumerate() {
        let bits = glyph(byte);
        for y in 0..CELL_H {
            for x in 0..CELL_W {
                let (px, py) = ((column + n) * CELL_W + x, row * CELL_H + y);
                if px >= screen.width as usize || py >= screen.height as usize {
                    continue;
                }
                let lit = x < CELL_W - 1 && bits.get(y).is_some_and(|row| row & 0x10 >> x != 0);
                // SAFETY: inside the screen, as just seen; see `show`.
                unsafe { screen.pixels.add(py * screen.stride + px).write_volatile(screen.order.put(if lit { PLAIN } else { GROUND })) };
            }
        }
    }
}
