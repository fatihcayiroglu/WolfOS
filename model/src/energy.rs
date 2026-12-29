//! What the processors use, and which program it goes to (ADR-0499).
//!
//! Intel's and AMD's processors count the energy of the whole package in a
//! register. It says nothing of who used it: what is above the least the
//! machine was seen to need is shared among the programs by the processor
//! time each had. That is an estimate and is called one.
use crate::cpu_speed::{Leaves, Registers};

const INTEL_UNIT: u32 = 0x606;
const INTEL_PACKAGE: u32 = 0x611;
const AMD_UNIT: u32 = 0xc001_0299;
const AMD_PACKAGE: u32 = 0xc001_029b;

/// The package's counter: 32 bits of 2^-`shift` joules, which wrap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Meter {
    register: u32,
    shift: u32,
    last: u32,
}

impl Meter {
    /// None in a virtual machine, whose host has the meter, and on
    /// processors without one.
    pub fn start(leaves: &Leaves, msr: &mut impl Registers) -> Option<Self> {
        let (unit, register) = leaves.energy_registers().map(|amd| if amd { (AMD_UNIT, AMD_PACKAGE) } else { (INTEL_UNIT, INTEL_PACKAGE) })?;
        let shift = (msr.read(unit)? >> 8 & 0x1f) as u32;
        let last = msr.read(register)? as u32;
        // One that never counted, or in whole joules, is none.
        (shift != 0 && last != 0).then_some(Self { register, shift, last })
    }

    /// Microjoules since the last time. It has to be asked more often than
    /// the counter wraps, which takes a minute at the very least.
    pub fn step(&mut self, msr: &mut impl Registers) -> Option<u64> {
        let now = msr.read(self.register)? as u32;
        let units = now.wrapping_sub(core::mem::replace(&mut self.last, now));
        Some((u64::from(units) * 1_000_000) >> self.shift)
    }
}

/// What a program used so far.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Part {
    pid: u64,
    /// The clock's ticks it ran, as they stood last.
    ticks: u64,
    microjoules: u64,
}

/// The programs' parts. Times are in the clock's ticks.
#[derive(Clone, Copy, Debug)]
pub struct Ledger<const N: usize> {
    parts: [Part; N],
    /// The least the package used, in microjoules a tick.
    least: Option<u64>,
    milliwatts: Option<u32>,
}

impl<const N: usize> Ledger<N> {
    pub const NEW: Self = Self { parts: [Part { pid: 0, ticks: 0, microjoules: 0 }; N], least: None, milliwatts: None };

    /// `used` microjoules went in `passed` ticks of `hz` a second, in which
    /// the processors were at work for `busy` ticks together. `programs`:
    /// each one that lives, and the ticks it ran since it began.
    pub fn step(&mut self, used: u64, passed: u64, hz: u32, busy: u64, programs: impl Iterator<Item = (u64, u64)>) {
        if passed == 0 {
            return;
        }
        self.milliwatts = u32::try_from(used * u64::from(hz) / passed / 1000).ok();
        let rate = used / passed;
        let least = self.least.map_or(rate, |least| least.min(rate));
        self.least = Some(least);
        let above = used.saturating_sub(least * passed);
        let before = core::mem::replace(&mut self.parts, [Part::default(); N]);
        for (place, (pid, ticks)) in self.parts.iter_mut().zip(programs) {
            let old = before.iter().find(|part| part.pid == pid && pid != 0).copied().unwrap_or(Part { pid, ticks: 0, microjoules: 0 });
            let ran = ticks.saturating_sub(old.ticks);
            // The two counts are not taken at the same moment.
            let share = above as u128 * u128::from(ran) / u128::from(busy.max(ran).max(1));
            *place = Part { pid, ticks, microjoules: old.microjoules + share as u64 };
        }
    }

    /// What the processors use now.
    pub fn milliwatts(&self) -> Option<u32> {
        self.milliwatts
    }

    /// Millijoules that about went to `pid`.
    pub fn of(&self, pid: u64) -> Option<u64> {
        self.parts.iter().find(|part| part.pid == pid && pid != 0).map(|part| part.microjoules / 1000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Msrs(HashMap<u32, u64>);
    impl Registers for Msrs {
        fn read(&mut self, register: u32) -> Option<u64> { self.0.get(&register).copied() }
        fn write(&mut self, _: u32, _: u64) -> bool { panic!("nothing is written to read a meter") }
    }

    fn intel() -> Leaves { Leaves { vendor: *b"GenuineIntel", leaf1: [0x000906ea, 0], ..Leaves::default() } }
    fn amd() -> Leaves { Leaves { vendor: *b"AuthenticAMD", leaf1: [0x00870f10, 0], power: 1 << 14, ..Leaves::default() } }

    #[test]
    fn a_package_counts_in_its_own_unit_and_wraps() {
        for (leaves, unit, package) in [(intel(), INTEL_UNIT, INTEL_PACKAGE), (amd(), AMD_UNIT, AMD_PACKAGE)] {
            let mut msrs = Msrs([(unit, 0xa0e03), (package, 0xffff_c000)].into());
            let mut meter = Meter::start(&leaves, &mut msrs).unwrap();
            // 2^14 units are a joule.
            msrs.0.insert(package, 0);
            assert_eq!(meter.step(&mut msrs), Some(1_000_000));
            msrs.0.insert(package, 1 << 13);
            assert_eq!((meter.step(&mut msrs), meter.step(&mut msrs)), (Some(500_000), Some(0)));
        }
    }

    #[test]
    fn where_there_is_no_meter_there_is_none() {
        let all = || Msrs([(INTEL_UNIT, 0xa0e03), (INTEL_PACKAGE, 5), (AMD_UNIT, 0xa0e03), (AMD_PACKAGE, 5)].into());
        let guest = Leaves { leaf1: [0x000906ea, 1 << 31], ..intel() };
        let old = Leaves { leaf1: [0x000106a5, 0], ..intel() };
        let atom = Leaves { leaf1: [0x00030678, 0], ..intel() };
        for leaves in [guest, old, atom, Leaves { power: 0, ..amd() }, Leaves { vendor: *b"CentaurHauls", ..intel() }] {
            assert_eq!(Meter::start(&leaves, &mut all()), None);
        }
        for missing in [vec![], vec![(INTEL_UNIT, 0xa0e03)], vec![(INTEL_UNIT, 0xa0e03), (INTEL_PACKAGE, 0)], vec![(INTEL_UNIT, 0), (INTEL_PACKAGE, 5)]] {
            assert_eq!(Meter::start(&intel(), &mut Msrs(missing.into_iter().collect())), None);
        }
    }

    #[test]
    fn what_is_above_the_least_goes_to_who_ran() {
        let mut ledger = Ledger::<4>::NEW;
        // Two watts with nothing to do.
        ledger.step(2_000_000, 100, 100, 0, [(1, 0), (2, 0)].into_iter());
        assert_eq!((ledger.milliwatts(), ledger.of(1), ledger.of(2), ledger.of(0)), (Some(2000), Some(0), Some(0), None));
        // Ten for a second, of which one ran three times as long.
        ledger.step(10_000_000, 100, 100, 100, [(1, 75), (2, 25)].into_iter());
        assert_eq!((ledger.milliwatts(), ledger.of(1), ledger.of(2)), (Some(10_000), Some(6000), Some(2000)));
        // Half of the work is the system's own; one program ended.
        ledger.step(10_000_000, 100, 100, 100, [(2, 75)].into_iter());
        assert_eq!((ledger.of(1), ledger.of(2)), (None, Some(6000)));
        // The least is found out later, and no time is no step.
        ledger.step(1_000_000, 100, 100, 1, [(2, 75)].into_iter());
        ledger.step(0, 0, 100, 0, [(2, 1000)].into_iter());
        assert_eq!((ledger.milliwatts(), ledger.of(2)), (Some(1000), Some(6000)));
        // A program that ran longer than the processors were seen busy.
        ledger.step(2_000_000, 100, 100, 10, [(2, 95)].into_iter());
        assert_eq!(ledger.of(2), Some(7000));
        // More programs than places: the first ones count.
        ledger.step(2_000_000, 100, 100, 5, (1..9).map(|pid| (pid, 1)));
        assert_eq!((ledger.of(4), ledger.of(5)), (Some(200), None));
    }
}
