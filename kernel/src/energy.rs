//! What the processors and each program use (ADR-0499), as
//! `wolfos_model::energy` counts it: once a second, from the desktop's loop.
use wolfos_model::energy::{Ledger, Meter};

use crate::cpu_speed::{Own, leaves};
use crate::{ap_desktop, serial, user_app};

/// As many programs as `user_app` runs at once.
type Programs = Ledger<{ user_app::MAX }>;

struct State {
    meter: Option<Meter>,
    programs: Programs,
    /// The clock's ticks, and all processors' busy ones, at the last look.
    before: (u64, u64),
}

static mut STATE: State = State { meter: None, programs: Programs::NEW, before: (0, 0) };

fn state() -> &'static mut State {
    // SAFETY: BSP only, outside interrupt handlers; the functions below don't
    // call each other and keep nothing of it.
    unsafe { &mut *(&raw mut STATE) }
}

fn clock() -> (u64, u64) {
    let (ticks, busy) = ap_desktop::usage();
    (ticks, busy.into_iter().flatten().sum())
}

/// Look for the meter, on the BSP.
#[inline(never)]
pub fn start() {
    let state = state();
    state.meter = Meter::start(&leaves(), &mut Own);
    state.before = clock();
    serial::write_fmt(format_args!("WOLFOS_ENERGY meter={}\n", u8::from(state.meter.is_some())));
}

/// Once a second.
#[inline(never)]
pub fn step() {
    let State { meter: Some(meter), programs, before } = state() else { return };
    let Some(used) = meter.step(&mut Own) else { return };
    let now = clock();
    let mut each = [(0, 0); user_app::MAX];
    let mut count = 0;
    user_app::each(|program| if let Some(place) = each.get_mut(count) {
        *place = (program.pid, program.ticks);
        count += 1;
    });
    programs.step(used, now.0.saturating_sub(before.0), user_app::TICK_HZ, now.1.saturating_sub(before.1), each[..count].iter().copied());
    *before = now;
}

/// What the processors use now, in mW.
pub fn milliwatts() -> Option<u32> {
    state().programs.milliwatts()
}

/// What about went to a program since it began, in mJ.
pub fn of(pid: u64) -> Option<u64> {
    let state = state();
    state.meter.and_then(|_| state.programs.of(pid))
}
