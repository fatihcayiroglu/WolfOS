//! Pure register layout and arithmetic for programming one HPET comparator
//! to deliver its interrupt as a front-side-bus (MSI) message to a chosen
//! local APIC. No MMIO here: `hpet_ap_timer_smoke` does the accesses.
//!
//! Every access the proof makes is 32 bits wide, because the QEMU 8.2 HPET
//! model only accepts 4-byte accesses (the specification allows both). That
//! shapes three rules this module encodes:
//! - the 64-bit main counter is read high, low, high and accepted only when
//!   both high halves agree (`join_counter`);
//! - a comparator is written high half first while its interrupt is still
//!   disabled, so no half-written value can ever raise an interrupt;
//! - a periodic timer is armed in two steps (`periodic_rate_config`): the
//!   first deadline is written in one-shot mode, then the timer is switched
//!   to periodic mode without `TN_SET_VALUE`, where a comparator write sets
//!   the period alone.

/// General capabilities and ID, low half (the high half is the period).
pub const REG_ID: usize = 0x00;
/// Counter clock period in femtoseconds.
pub const REG_PERIOD: usize = 0x04;
pub const REG_CONFIG: usize = 0x10;
pub const REG_COUNTER_LOW: usize = 0xf0;
pub const REG_COUNTER_HIGH: usize = 0xf4;
/// General configuration: main counter runs and timers may interrupt.
pub const CONFIG_ENABLE: u32 = 1 << 0;
/// General configuration: timers 0 and 1 replace the PIT and RTC IRQs.
pub const CONFIG_LEGACY: u32 = 1 << 1;
/// The ID register's count field: comparators minus one.
pub const MAX_TIMERS: usize = 32;
/// The register window the specification and QEMU give one block.
pub const WINDOW_BYTES: usize = 0x400;

pub const TN_LEVEL: u32 = 1 << 1;
pub const TN_ENABLE: u32 = 1 << 2;
pub const TN_PERIODIC: u32 = 1 << 3;
pub const TN_PERIODIC_CAP: u32 = 1 << 4;
pub const TN_SIZE_CAP: u32 = 1 << 5;
pub const TN_SET_VALUE: u32 = 1 << 6;
pub const TN_32BIT: u32 = 1 << 8;
pub const TN_ROUTE_MASK: u32 = 0x1f << 9;
pub const TN_FSB_ENABLE: u32 = 1 << 14;
pub const TN_FSB_CAP: u32 = 1 << 15;
/// Every writable bit of a timer's configuration register.
pub const TN_WRITABLE: u32 =
    TN_LEVEL | TN_ENABLE | TN_PERIODIC | TN_SET_VALUE | TN_32BIT | TN_ROUTE_MASK | TN_FSB_ENABLE;

const MSI_ADDRESS_BASE: u32 = 0xfee0_0000;
const MSI_DESTINATION_SHIFT: u32 = 12;
const FEMTOSECONDS_PER_MICROSECOND: u128 = 1_000_000_000;

pub const fn timer_config(timer: usize) -> usize {
    0x100 + 0x20 * timer
}
pub const fn timer_comparator_low(timer: usize) -> usize {
    timer_config(timer) + 8
}
pub const fn timer_comparator_high(timer: usize) -> usize {
    timer_config(timer) + 0xc
}
/// FSB interrupt route: the message data is the low half, the address the
/// high half.
pub const fn timer_fsb_data(timer: usize) -> usize {
    timer_config(timer) + 0x10
}
pub const fn timer_fsb_address(timer: usize) -> usize {
    timer_config(timer) + 0x14
}

/// Whether every register of comparator `timer` lies inside the block's
/// window. With 32 comparators the last eight would not: QEMU decodes
/// nothing past 0x3ff, so the proof never picks them.
pub const fn timer_in_window(timer: usize) -> bool {
    timer_fsb_address(timer) + 4 <= WINDOW_BYTES
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    NoFsbTimer,
    InvalidVector,
    InvalidDestination,
    ZeroPeriod,
    TooLong,
}

impl PlanError {
    pub fn reason(self) -> &'static str {
        match self {
            PlanError::NoFsbTimer => "no_fsb_capable_timer",
            PlanError::InvalidVector => "invalid_vector",
            PlanError::InvalidDestination => "invalid_destination",
            PlanError::ZeroPeriod => "zero_period",
            PlanError::TooLong => "interval_too_long",
        }
    }
}

/// What one comparator can do, from its configuration register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerCaps {
    pub fsb: bool,
    pub periodic: bool,
    pub wide: bool,
}

pub fn timer_caps(config: u32) -> TimerCaps {
    TimerCaps {
        fsb: config & TN_FSB_CAP != 0,
        periodic: config & TN_PERIODIC_CAP != 0,
        wide: config & TN_SIZE_CAP != 0,
    }
}

/// The first comparator from 2 up, inside the window, that can send FSB
/// messages, count 64-bit deadlines and run periodically. Comparators 0 and 1 are skipped: legacy
/// replacement routing can take them over for the PIT and RTC lines.
pub fn pick_fsb_timer(caps: &[TimerCaps]) -> Result<usize, PlanError> {
    caps.iter()
        .enumerate()
        .skip(2)
        .find(|(timer, caps)| timer_in_window(*timer) && caps.fsb && caps.periodic && caps.wide)
        .map(|(timer, _)| timer)
        .ok_or(PlanError::NoFsbTimer)
}

/// Interrupt off, one-shot, 64-bit, edge, FSB delivery selected. Read-only
/// and reserved bits are kept as read.
pub const fn one_shot_config(current: u32) -> u32 {
    (current & !TN_WRITABLE) | TN_FSB_ENABLE
}

/// Periodic, interrupt still off, without `TN_SET_VALUE`: the next
/// comparator write sets the period and leaves the armed deadline alone.
pub const fn periodic_rate_config(current: u32) -> u32 {
    one_shot_config(current) | TN_PERIODIC
}

pub const fn enabled(config: u32) -> u32 {
    config | TN_ENABLE
}

/// The FSB route for a fixed, edge, physical-destination message to one
/// xAPIC ID: (address, data).
pub fn fsb_message(destination_apic_id: u32, vector: u8) -> Result<(u32, u32), PlanError> {
    if !(0x20..=0xfe).contains(&vector) {
        return Err(PlanError::InvalidVector);
    }
    // 0xff is broadcast in physical mode; only 0..=0xfe names one CPU.
    if destination_apic_id > 0xfe {
        return Err(PlanError::InvalidDestination);
    }
    Ok((
        MSI_ADDRESS_BASE | (destination_apic_id << MSI_DESTINATION_SHIFT),
        u32::from(vector),
    ))
}

/// Counter ticks covering at least `microseconds`, from the device's own
/// period. Never zero; refuses intervals past 2^62 ticks so a deadline can
/// always be added to a counter reading without the sign test wrapping.
pub fn ticks_for_us(microseconds: u64, period_fs: u32) -> Result<u64, PlanError> {
    if period_fs == 0 {
        return Err(PlanError::ZeroPeriod);
    }
    let femtoseconds = u128::from(microseconds) * FEMTOSECONDS_PER_MICROSECOND;
    let ticks = femtoseconds.div_ceil(u128::from(period_fs)).max(1);
    if ticks > 1 << 62 {
        return Err(PlanError::TooLong);
    }
    Ok(ticks as u64)
}

/// Whole microseconds in `ticks`, rounded down.
pub fn ticks_to_us(ticks: u64, period_fs: u32) -> u64 {
    let femtoseconds = u128::from(ticks) * u128::from(period_fs);
    (femtoseconds / FEMTOSECONDS_PER_MICROSECOND).min(u128::from(u64::MAX)) as u64
}

/// A 64-bit counter value from a high, low, high sequence of 32-bit reads,
/// or `None` when the low half wrapped between them.
pub const fn join_counter(high_before: u32, low: u32, high_after: u32) -> Option<u64> {
    if high_before == high_after {
        Some(((high_before as u64) << 32) | low as u64)
    } else {
        None
    }
}

pub const fn low_half(value: u64) -> u32 {
    value as u32
}
pub const fn high_half(value: u64) -> u32 {
    (value >> 32) as u32
}

/// `reading` is at or past `deadline` on the same free-running counter.
pub const fn at_or_after(reading: u64, deadline: u64) -> bool {
    (reading.wrapping_sub(deadline) as i64) >= 0
}

/// The `k`-th interrupt (from 0) of a periodic comparator first armed at
/// `first` with `period` can never come before `first + k * period`:
/// whether the hardware delivers every match or, like QEMU, skips matches
/// it is late for, each delivery consumes at least one period.
pub const fn periodic_not_early(arrival: u64, k: u64, first: u64, period: u64) -> bool {
    at_or_after(arrival, first.wrapping_add(k.wrapping_mul(period)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QEMU 8.2 with `hpet.msi=on`: periodic, 64-bit and FSB capable.
    const QEMU_TIMER: u32 = TN_PERIODIC_CAP | TN_SIZE_CAP | TN_FSB_CAP;

    #[test]
    fn registers_follow_the_specification_layout() {
        assert_eq!(timer_config(0), 0x100);
        assert_eq!(timer_comparator_low(2), 0x148);
        assert_eq!(timer_comparator_high(2), 0x14c);
        assert_eq!(timer_fsb_data(2), 0x150);
        assert_eq!(timer_fsb_address(2), 0x154);
        // Comparators 0..=23 fit the 1 KiB window; 24..=31 would not.
        assert!(timer_in_window(23));
        assert!(!timer_in_window(24));
        assert!(!timer_in_window(MAX_TIMERS - 1));
        assert_eq!(TN_WRITABLE, 0x7f4e);
    }

    #[test]
    fn picks_the_first_full_comparator_from_two_up() {
        let full = timer_caps(QEMU_TIMER);
        let plain = timer_caps(TN_PERIODIC_CAP | TN_SIZE_CAP);
        assert_eq!(pick_fsb_timer(&[full, full, full]), Ok(2));
        assert_eq!(pick_fsb_timer(&[full, full, plain, full]), Ok(3));
        assert_eq!(pick_fsb_timer(&[full, full]), Err(PlanError::NoFsbTimer));
        let mut many = [plain; MAX_TIMERS];
        many[24] = full;
        assert_eq!(pick_fsb_timer(&many), Err(PlanError::NoFsbTimer));
        many[23] = full;
        assert_eq!(pick_fsb_timer(&many), Ok(23));
        assert_eq!(
            pick_fsb_timer(&[plain, plain, plain]),
            Err(PlanError::NoFsbTimer)
        );
        let narrow = timer_caps(TN_PERIODIC_CAP | TN_FSB_CAP);
        let one_shot = timer_caps(TN_SIZE_CAP | TN_FSB_CAP);
        assert_eq!(
            pick_fsb_timer(&[full, full, narrow, one_shot]),
            Err(PlanError::NoFsbTimer)
        );
    }

    #[test]
    fn configurations_set_only_what_each_step_needs() {
        // Start from a timer someone left level-triggered, periodic, 32-bit
        // and routed to I/O APIC input 20: every writable bit is replaced.
        let dirty = QEMU_TIMER | TN_LEVEL | TN_PERIODIC | TN_32BIT | (20 << 9) | TN_SET_VALUE;
        let one_shot = one_shot_config(dirty);
        assert_eq!(one_shot, QEMU_TIMER | TN_FSB_ENABLE);
        assert_eq!(
            one_shot & (TN_ENABLE | TN_PERIODIC | TN_32BIT | TN_LEVEL),
            0
        );
        let periodic = periodic_rate_config(dirty);
        assert_eq!(periodic, QEMU_TIMER | TN_FSB_ENABLE | TN_PERIODIC);
        assert_eq!(periodic & (TN_SET_VALUE | TN_ENABLE), 0);
        assert_eq!(enabled(one_shot), one_shot | TN_ENABLE);
        // Read-only capability bits survive.
        assert_eq!(enabled(one_shot) & QEMU_TIMER, QEMU_TIMER);
    }

    #[test]
    fn fsb_messages_name_one_cpu_and_a_real_vector() {
        assert_eq!(fsb_message(1, 0x61), Ok((0xfee0_1000, 0x61)));
        assert_eq!(fsb_message(0xfe, 0x61), Ok((0xfeef_e000, 0x61)));
        assert_eq!(fsb_message(0xff, 0x61), Err(PlanError::InvalidDestination));
        assert_eq!(fsb_message(1, 0x1f), Err(PlanError::InvalidVector));
        assert_eq!(fsb_message(1, 0xff), Err(PlanError::InvalidVector));
    }

    #[test]
    fn intervals_come_from_the_device_period() {
        // QEMU: 10 ns per tick.
        assert_eq!(ticks_for_us(1_000, 10_000_000), Ok(100_000));
        assert_eq!(ticks_to_us(100_000, 10_000_000), 1_000);
        // A 69.841279 ns (14.318 MHz) clock rounds up, never down.
        assert_eq!(ticks_for_us(1, 69_841_279), Ok(15));
        assert_eq!(ticks_for_us(0, 10_000_000), Ok(1));
        assert_eq!(ticks_for_us(1, 0), Err(PlanError::ZeroPeriod));
        assert_eq!(ticks_for_us(u64::MAX, 1), Err(PlanError::TooLong));
    }

    #[test]
    fn counter_reads_reject_a_wrap_between_halves() {
        assert_eq!(join_counter(3, 0x10, 3), Some(0x3_0000_0010));
        assert_eq!(join_counter(3, 0xffff_ffff, 4), None);
        let value = 0x1234_5678_9abc_def0;
        assert_eq!(
            join_counter(high_half(value), low_half(value), high_half(value)),
            Some(value)
        );
    }

    #[test]
    fn deadlines_compare_across_a_wrap() {
        assert!(at_or_after(100, 100));
        assert!(at_or_after(101, 100));
        assert!(!at_or_after(99, 100));
        assert!(at_or_after(5, u64::MAX - 5));
        assert!(!at_or_after(u64::MAX - 5, 5));
    }

    #[test]
    fn periodic_arrivals_are_checked_against_whole_periods() {
        let first = 1_000;
        let period = 100;
        assert!(periodic_not_early(1_000, 0, first, period));
        assert!(periodic_not_early(1_250, 2, first, period));
        assert!(!periodic_not_early(1_150, 2, first, period));
        // A late tick that skipped two matches is still not early.
        assert!(periodic_not_early(1_420, 1, first, period));
    }
}
