//! Clocks. WolfOS counts a hundred ticks a second, and knows the time of day as
//! finely.

pub const SECOND: u64 = 1_000_000_000;
/// How long a tick is.
pub const TICK: u64 = SECOND / 100;

/// Nanoseconds since the machine started.
pub fn running() -> u64 {
    wolfos::ticks() * TICK
}

/// Nanoseconds since 1970, or since the start without a clock.
pub fn day() -> u64 {
    wolfos::exact_time().map_or_else(|_| running(), |hundredths| hundredths * TICK)
}

/// The tick `span` nanoseconds from now, rounded up.
pub fn after(span: u64) -> u64 {
    wolfos::ticks().saturating_add(span.div_ceil(TICK))
}
