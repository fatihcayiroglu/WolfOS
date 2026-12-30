//! Clocks. WolfOS counts a hundred ticks a second and knows the time of day in
//! seconds; between them the ticks say where in the second it is.

use crate::global::Global;

pub const SECOND: u64 = 1_000_000_000;
/// How long a tick is.
pub const TICK: u64 = SECOND / 100;

static DAY: Global<Option<(u64, u64)>> = Global::new(None);

/// Nanoseconds since the machine started.
pub fn running() -> u64 {
    wolfos::ticks() * TICK
}

/// Nanoseconds since 1970, or since the start without a clock.
pub fn day() -> u64 {
    let ticks = wolfos::ticks();
    let now = wolfos::time().unwrap_or(0);
    let mut kept = DAY.get();
    // Where the ticks were when a second began: as good as was seen so far.
    let (second, begun) = kept.get_or_insert((now, ticks));
    let expected = *second + (ticks - *begun) / 100;
    if expected == now + 1 {
        // The ticks are a little ahead: time stands still, and never goes back.
        return expected * SECOND - 1;
    }
    if now != expected {
        (*second, *begun) = (now, ticks);
    }
    *second * SECOND + (ticks - *begun) * TICK
}

/// The tick `span` nanoseconds from now, rounded up.
pub fn after(span: u64) -> u64 {
    wolfos::ticks().saturating_add(span.div_ceil(TICK))
}
