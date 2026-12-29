//! How fast the processors run and how deep they sleep (ADR-0488).
//!
//! What a processor offers is told by CPUID alone; its registers are touched
//! only if that promises them, and a register that isn't there after all ends
//! it. Nothing outside the range the processor names itself is ever asked
//! for, and voltages are its own business. In a virtual machine the host
//! rules: there nothing is touched.
use crate::power_policy::Profile;

/// The CPUID leaves needed, zero where the processor has none.
#[derive(Clone, Copy, Debug, Default)]
pub struct Leaves {
    pub vendor: [u8; 12],
    /// EAX and ECX.
    pub leaf1: [u32; 2],
    /// ECX and EDX.
    pub leaf5: [u32; 2],
    /// EAX and ECX.
    pub leaf6: [u32; 2],
    /// EAX: the base frequency in MHz.
    pub leaf16: u32,
    /// EDX of leaf 0x8000_0007.
    pub power: u32,
    /// EBX of leaf 0x8000_0008.
    pub extended: u32,
}

impl Leaves {
    fn intel(&self) -> bool { &self.vendor == b"GenuineIntel" }
    fn amd(&self) -> bool { &self.vendor == b"AuthenticAMD" }
    fn hypervisor(&self) -> bool { self.leaf1[1] >> 31 != 0 }
    fn family(&self) -> u32 {
        let base = self.leaf1[0] >> 8 & 15;
        if base == 15 { base + (self.leaf1[0] >> 20 & 0xff) } else { base }
    }
    /// Whether the package counts its energy as AMD's do (true) or Intel's.
    pub(crate) fn energy_registers(&self) -> Option<bool> {
        const COUNTS: u32 = 1 << 14;
        // Small ones whose unit is another.
        const ATOMS: [u32; 6] = [0x37, 0x4a, 0x4c, 0x4d, 0x5a, 0x5d];
        if self.hypervisor() {
            None
        } else if self.intel() && self.family() == 6 && (self.model() >= 0x3a || matches!(self.model(), 0x2a | 0x2d)) && !ATOMS.contains(&self.model()) {
            Some(false)
        } else {
            (self.amd() && self.family() >= 0x17 && self.power & COUNTS != 0).then_some(true)
        }
    }
    fn model(&self) -> u32 {
        (self.leaf1[0] >> 4 & 15) | (self.leaf1[0] >> 12 & 0xf0)
    }
}

/// The model-specific registers of the processor this runs on. None and
/// false: it has no such register or refuses the value.
pub trait Registers {
    fn read(&mut self, register: u32) -> Option<u64>;
    fn write(&mut self, register: u32, value: u64) -> bool;
}

const PLATFORM_INFO: u32 = 0xce;
const MPERF: u32 = 0xe7;
const APERF: u32 = 0xe8;
const PERF_CTL: u32 = 0x199;
const MISC_ENABLE: u32 = 0x1a0;
const TURBO_RATIOS: u32 = 0x1ad;
const ENERGY_BIAS: u32 = 0x1b0;
const PM_ENABLE: u32 = 0x770;
const HWP_CAPABILITIES: u32 = 0x771;
const HWP_REQUEST: u32 = 0x774;
const AMD_LIMIT: u32 = 0xc001_0061;
const AMD_CONTROL: u32 = 0xc001_0062;
const AMD_STATES: u32 = 0xc001_0064;
const CPPC_CAPABILITIES: u32 = 0xc001_02b0;
const CPPC_ENABLE: u32 = 0xc001_02b1;
const CPPC_REQUEST: u32 = 0xc001_02b3;

/// Intel's processors with SpeedStep's ratios in PLATFORM_INFO, before those
/// that set their own speed: Nehalem to Broadwell.
const RATIOS: [u32; 22] = [
    0x1a, 0x1e, 0x1f, 0x2e, 0x25, 0x2c, 0x2f, 0x2a, 0x2d, 0x3a, 0x3e, 0x3c, 0x3f, 0x45, 0x46, 0x3d, 0x47, 0x4f, 0x56, 0x4e, 0x5e, 0x55,
];

/// By what its speed is set.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Means {
    /// It can't be, for this reason.
    #[default]
    Unknown,
    Virtual,
    Firmware,
    /// The processor chooses, within limits it is given.
    Hwp { epp: bool },
    Cppc,
    /// The kernel chooses, one ratio or state at a time.
    SpeedStep,
    AmdStates,
}

impl Means {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "none",
            Self::Virtual => "virtual_machine",
            Self::Firmware => "firmware_off",
            Self::Hwp { .. } => "intel_hwp",
            Self::Cppc => "amd_cppc",
            Self::SpeedStep => "intel_speedstep",
            Self::AmdStates => "amd_pstates",
        }
    }
    /// For people, in at most 29 columns.
    pub fn text(self) -> &'static str {
        match self {
            Self::Unknown => "Speed not known how to set",
            Self::Virtual => "Speed set by the virtual host",
            Self::Firmware => "Speed control off in firmware",
            Self::Hwp { .. } => "Speed by Intel HWP",
            Self::Cppc => "Speed by AMD CPPC",
            Self::SpeedStep => "Speed by Intel SpeedStep",
            Self::AmdStates => "Speed by AMD P-states",
        }
    }
    pub fn works(self) -> bool {
        !matches!(self, Self::Unknown | Self::Virtual | Self::Firmware)
    }
    /// Whether the kernel has to follow how busy the processor is.
    pub fn follows(self) -> bool {
        matches!(self, Self::SpeedStep | Self::AmdStates)
    }
}

/// What is wanted of a processor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wish {
    /// Percent of its highest speed.
    pub ceiling: u8,
    pub profile: Profile,
    /// How much of the last second it had work, in percent.
    pub busy: u8,
}

impl Wish {
    pub const FULL: Self = Self { ceiling: 100, profile: Profile::Balanced, busy: 100 };

    /// As one number, never 0, to be handed from processor to processor.
    pub fn pack(self) -> u32 {
        1 << 24 | (self.profile as u32) << 16 | u32::from(self.busy) << 8 | u32::from(self.ceiling)
    }
    pub fn unpack(bits: u32) -> Option<Self> {
        let profile = *Profile::ALL.get((bits >> 16 & 0xff) as usize)?;
        (bits >> 24 == 1).then_some(Self { ceiling: bits as u8, profile, busy: (bits >> 8) as u8 })
    }
}

/// One processor's speed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Speed {
    pub means: Means,
    /// Of the processor's own scale; for AMD's states the frequencies in MHz.
    pub lowest: u16,
    pub highest: u16,
    /// Whether it counts how fast it really ran, and what 100% of that is.
    counts: bool,
    pub base_mhz: u16,
    bias: bool,
    /// AMD's states in use, the fastest first.
    states: [u16; 8],
}

impl Speed {
    /// What this processor can do, made ready to be told what to do. To run
    /// on each processor, for each has its own registers.
    pub fn start(leaves: &Leaves, msr: &mut impl Registers) -> Self {
        let means = |means| Self { means, ..Self::default() };
        if leaves.hypervisor() {
            return means(Means::Virtual);
        }
        let own = Self { counts: leaves.leaf6[1] & 1 != 0, base_mhz: leaves.leaf16 as u16, ..Self::default() };
        let found = if leaves.intel() {
            own.intel(leaves, msr)
        } else if leaves.amd() {
            own.amd(leaves, msr)
        } else {
            None
        };
        let found = found.unwrap_or(own);
        if found.means.works() && (found.lowest == 0 || found.lowest > found.highest) {
            return own;
        }
        found
    }

    fn intel(self, leaves: &Leaves, msr: &mut impl Registers) -> Option<Self> {
        let features = leaves.leaf6[0];
        let bias = leaves.leaf6[1] & 1 << 3 != 0;
        if features & 1 << 7 != 0 {
            // On until the next reset: it can't be switched off again.
            if !msr.write(PM_ENABLE, 1) || msr.read(PM_ENABLE)? & 1 == 0 {
                return Some(Self { means: Means::Firmware, ..self });
            }
            let can = msr.read(HWP_CAPABILITIES)?.to_le_bytes();
            let epp = features & 1 << 10 != 0;
            return Some(Self { means: Means::Hwp { epp }, lowest: can[3].into(), highest: can[0].into(), bias: bias && !epp, ..self });
        }
        if leaves.leaf1[1] & 1 << 7 == 0 || leaves.family() != 6 || !RATIOS.contains(&leaves.model()) {
            return None;
        }
        if msr.read(MISC_ENABLE)? & 1 << 16 == 0 {
            return Some(Self { means: Means::Firmware, ..self });
        }
        let info = msr.read(PLATFORM_INFO)?.to_le_bytes();
        let (nominal, lowest) = (u16::from(info[1]), u16::from(info[5]));
        let turbo = if features & 1 << 1 != 0 { msr.read(TURBO_RATIOS)? as u8 } else { 0 };
        // Nehalem's ratios count 133 MHz, the later ones' 100.
        let clock = if matches!(leaves.model(), 0x1a | 0x1e | 0x1f | 0x2e | 0x25 | 0x2c | 0x2f) { 133 } else { 100 };
        let base_mhz = if self.base_mhz != 0 { self.base_mhz } else { nominal * clock };
        Some(Self { means: Means::SpeedStep, lowest, highest: nominal.max(turbo.into()), bias, base_mhz, ..self })
    }

    fn amd(mut self, leaves: &Leaves, msr: &mut impl Registers) -> Option<Self> {
        let family = leaves.family();
        let states = leaves.power & 1 << 7 != 0 && matches!(family, 0x17 | 0x19 | 0x1a);
        if states {
            let last = (msr.read(AMD_LIMIT)? >> 4 & 7) as usize;
            for n in 0..=last {
                let state = msr.read(AMD_STATES + n as u32)?;
                if state >> 63 == 0 { break; }
                let mhz = if family == 0x1a {
                    (state & 0xfff) as u32 * 5
                } else {
                    let by = (state >> 8 & 0x3f) as u32;
                    if by == 0 { break; }
                    (state & 0xff) as u32 * 200 / by
                };
                self.states[n] = mhz as u16;
            }
            self.base_mhz = self.states[0];
        }
        if leaves.extended & 1 << 27 != 0 {
            if !msr.write(CPPC_ENABLE, 1) || msr.read(CPPC_ENABLE)? & 1 == 0 {
                return Some(Self { means: Means::Firmware, ..self });
            }
            let can = msr.read(CPPC_CAPABILITIES)?.to_le_bytes();
            return Some(Self { means: Means::Cppc, lowest: can[0].into(), highest: can[3].into(), ..self });
        }
        let last = *self.states.iter().take_while(|&&mhz| mhz != 0).last()?;
        Some(Self { means: Means::AmdStates, lowest: last, highest: self.states[0], ..self })
    }

    /// The speed for a wish, of the processor's own scale.
    pub fn level(&self, wish: Wish) -> u16 {
        let of = |percent: u8| (u32::from(self.highest) * u32::from(percent.min(100)) / 100) as u16;
        let most = of(wish.ceiling).clamp(self.lowest, self.highest);
        if !self.means.follows() || wish.profile == Profile::Performance || wish.busy >= 80 {
            return most;
        }
        // So fast that it would have been busy for four fifths of the time.
        of(wish.busy + wish.busy / 4).clamp(self.lowest, most)
    }

    /// Tell this processor. False if it refused, and then for good.
    pub fn tell(&mut self, wish: Wish, msr: &mut impl Registers) -> bool {
        let level = self.level(wish);
        // From speed at any price to saving at any price.
        let (epp, bias) = match wish.profile {
            Profile::Performance => (0, 0),
            Profile::Balanced => (0x80, 6),
            Profile::Saver => (0xc0, 15),
        };
        let done = match self.means {
            Means::Hwp { epp: takes } => msr.read(HWP_REQUEST).is_some_and(|old| {
                let epp = if takes { epp } else { 0 };
                msr.write(HWP_REQUEST, old & !0xffff_ffff | epp << 24 | u64::from(level) << 8 | u64::from(self.lowest))
            }),
            Means::Cppc => msr.read(CPPC_REQUEST).is_some_and(|old| {
                msr.write(CPPC_REQUEST, old & !0xffff_ffff | epp << 24 | u64::from(self.lowest) << 8 | u64::from(level))
            }),
            Means::SpeedStep => msr.read(PERF_CTL).is_some_and(|old| msr.write(PERF_CTL, old & !0xffff | u64::from(level) << 8)),
            Means::AmdStates => {
                let state = self.states.iter().position(|&mhz| mhz != 0 && mhz <= level).unwrap_or(0);
                msr.write(AMD_CONTROL, state as u64)
            }
            _ => return false,
        };
        let done = done && (!self.bias || msr.read(ENERGY_BIAS).is_some_and(|old| msr.write(ENERGY_BIAS, old & !15 | bias)));
        if !done {
            self.means = Means::Unknown;
        }
        done
    }

    /// The cycles it really ran and those it would have at its base speed.
    pub fn counters(&self, msr: &mut impl Registers) -> Option<(u64, u64)> {
        (self.counts && self.base_mhz != 0).then(|| Some((msr.read(APERF)?, msr.read(MPERF)?))).flatten()
    }

    /// The speed between two looks at the counters, in MHz.
    pub fn mhz(&self, before: (u64, u64), after: (u64, u64)) -> Option<u16> {
        let (ran, base) = (after.0.wrapping_sub(before.0), after.1.wrapping_sub(before.1));
        // Counters that were reset between the two tell nothing.
        (base != 0 && base >> 48 == 0 && ran >> 48 == 0)
            .then(|| (u128::from(ran) * u128::from(self.base_mhz) / u128::from(base)).try_into().ok()).flatten()
    }
}

/// How a processor without work sleeps until an interrupt: the hint for its
/// MWAIT, or none for HLT. Deeper sleep takes longer to wake from.
pub fn sleep_hint(leaves: &Leaves, profile: Profile) -> Option<u32> {
    let extensions = leaves.leaf5[0] & 1 != 0;
    let steady_clock = leaves.power & 1 << 8 != 0;
    if leaves.hypervisor() || !leaves.intel() || leaves.leaf1[1] & 1 << 3 == 0 || !extensions || !steady_clock {
        return None;
    }
    let deepest = match profile {
        Profile::Performance => return None,
        Profile::Balanced => 3,
        Profile::Saver => 7,
    };
    // From C2 on: C1 is what HLT does.
    (2..=deepest).rev().find(|state| leaves.leaf5[1] >> (4 * state) & 15 != 0).map(|state| (state - 1) << 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Registers that exist, and those that take no value.
    #[derive(Default)]
    struct Fake(BTreeMap<u32, u64>, Vec<u32>);
    impl Registers for Fake {
        fn read(&mut self, register: u32) -> Option<u64> { self.0.get(&register).copied() }
        fn write(&mut self, register: u32, value: u64) -> bool {
            let taken = !self.1.contains(&register) && self.0.contains_key(&register);
            if taken { self.0.insert(register, value); }
            taken
        }
    }
    use std::vec::Vec;
    fn fake(registers: &[(u32, u64)]) -> Fake { Fake(registers.iter().copied().collect(), Vec::new()) }

    const LAPTOP: Leaves = Leaves {
        vendor: *b"GenuineIntel", leaf1: [0x806ec, 1 << 3 | 1 << 7], leaf5: [3, 0x1114_2120], leaf6: [1 << 1 | 1 << 7 | 1 << 10, 1 | 1 << 3],
        leaf16: 1800, power: 1 << 8, extended: 0,
    };
    fn wish(ceiling: u8, profile: Profile, busy: u8) -> Wish { Wish { ceiling, profile, busy } }

    #[test]
    fn a_processor_that_chooses_itself_is_given_limits_it_named() {
        let mut msr = fake(&[(PM_ENABLE, 0), (HWP_CAPABILITIES, 0x0408_122e), (HWP_REQUEST, 0x123_8000_ff01), (ENERGY_BIAS, 6)]);
        let mut speed = Speed::start(&LAPTOP, &mut msr);
        assert_eq!((speed.means, speed.lowest, speed.highest, msr.0[&PM_ENABLE]), (Means::Hwp { epp: true }, 4, 46, 1));
        assert!(speed.tell(wish(50, Profile::Saver, 100), &mut msr));
        assert_eq!(msr.0[&HWP_REQUEST], 0x123_c000_1704);
        assert!(speed.tell(wish(100, Profile::Performance, 0), &mut msr));
        assert_eq!(msr.0[&HWP_REQUEST], 0x123_0000_2e04);
        // Never below what it can do, however low the ceiling.
        assert!(speed.tell(wish(1, Profile::Balanced, 0), &mut msr));
        assert_eq!((msr.0[&HWP_REQUEST], msr.0[&ENERGY_BIAS]), (0x123_8000_0404, 6));
        // Without a preference in the request, that has its own register.
        let older = Leaves { leaf6: [1 << 7, 1 << 3], ..LAPTOP };
        let mut speed = Speed::start(&older, &mut msr);
        assert!(speed.tell(wish(100, Profile::Saver, 0), &mut msr));
        assert_eq!((msr.0[&HWP_REQUEST], msr.0[&ENERGY_BIAS]), (0x123_0000_2e04, 15));
    }

    #[test]
    fn registers_that_are_not_there_or_refuse_end_it() {
        assert_eq!(Speed::start(&LAPTOP, &mut fake(&[])).means, Means::Firmware);
        assert_eq!(Speed::start(&LAPTOP, &mut fake(&[(PM_ENABLE, 0)])).means, Means::Unknown);
        // A range that makes no sense is none.
        for can in [0u64, 0x3000_0010, 0x0000_0020] {
            assert_eq!(Speed::start(&LAPTOP, &mut fake(&[(PM_ENABLE, 0), (HWP_CAPABILITIES, can)])).means, Means::Unknown, "{can:#x}");
        }
        let mut msr = fake(&[(PM_ENABLE, 0), (HWP_CAPABILITIES, 0x0408_122e), (HWP_REQUEST, 0)]);
        let mut speed = Speed::start(&LAPTOP, &mut msr);
        msr.1.push(HWP_REQUEST);
        assert!(!speed.tell(Wish::FULL, &mut msr) && speed.means == Means::Unknown && !speed.tell(Wish::FULL, &mut msr));
    }

    #[test]
    fn in_a_virtual_machine_and_on_unknown_makes_nothing_is_touched() {
        struct Never;
        impl Registers for Never {
            fn read(&mut self, _: u32) -> Option<u64> { panic!("read") }
            fn write(&mut self, _: u32, _: u64) -> bool { panic!("written") }
        }
        let guest = Leaves { leaf1: [LAPTOP.leaf1[0], LAPTOP.leaf1[1] | 1 << 31], ..LAPTOP };
        assert_eq!(Speed::start(&guest, &mut Never).means, Means::Virtual);
        assert_eq!(sleep_hint(&guest, Profile::Saver), None);
        for vendor in [*b"CentaurHauls", [0; 12]] {
            assert_eq!(Speed::start(&Leaves { vendor, ..LAPTOP }, &mut Never).means, Means::Unknown);
        }
        // Intel's without either way, and AMD's of another family.
        assert_eq!(Speed::start(&Leaves { leaf1: [0x006f6, 1 << 7], leaf6: [0; 2], ..LAPTOP }, &mut Never).means, Means::Unknown);
        assert_eq!(Speed::start(&Leaves { vendor: *b"AuthenticAMD", leaf1: [0x100f43, 0], power: 1 << 7, ..LAPTOP }, &mut Never).means, Means::Unknown);
    }

    #[test]
    fn speedstep_follows_the_work() {
        let haswell = Leaves { leaf1: [0x40651, 1 << 7], leaf6: [1 << 1, 1 | 1 << 3], leaf16: 0, ..LAPTOP };
        let mut msr = fake(&[(MISC_ENABLE, 1 << 16), (PLATFORM_INFO, 8 << 40 | 20 << 8), (TURBO_RATIOS, 0x1c1c_1c1e), (PERF_CTL, 1 << 32), (ENERGY_BIAS, 0)]);
        let mut speed = Speed::start(&haswell, &mut msr);
        assert_eq!((speed.means, speed.lowest, speed.highest, speed.base_mhz), (Means::SpeedStep, 8, 30, 2000));
        for (busy, ratio) in [(0, 8), (40, 15), (79, 29), (80, 30), (100, 30)] {
            assert!(speed.tell(wish(100, Profile::Balanced, busy), &mut msr));
            assert_eq!(msr.0[&PERF_CTL], 1 << 32 | ratio << 8, "{busy}");
        }
        assert_eq!(speed.level(wish(50, Profile::Saver, 100)), 15);
        assert_eq!(speed.level(wish(100, Profile::Performance, 0)), 30);
        msr.0.insert(MISC_ENABLE, 0);
        assert_eq!(Speed::start(&haswell, &mut msr).means, Means::Firmware);
    }

    #[test]
    fn amds_states_and_limits_are_used() {
        let zen = Leaves { vendor: *b"AuthenticAMD", leaf1: [0x800f82, 0], power: 1 << 7, extended: 0, ..LAPTOP };
        let state = |fid: u64, by: u64| 1 << 63 | by << 8 | fid;
        let mut msr = fake(&[(AMD_LIMIT, 2 << 4), (AMD_CONTROL, 0), (AMD_STATES, state(0x90, 8)), (AMD_STATES + 1, state(0x70, 10)), (AMD_STATES + 2, state(0x58, 8 * 2 - 4))]);
        let mut speed = Speed::start(&zen, &mut msr);
        assert_eq!((speed.means, speed.lowest, speed.highest, speed.base_mhz), (Means::AmdStates, 1466, 3600, 3600));
        for (ceiling, busy, state) in [(100, 100, 0), (100, 0, 2), (70, 100, 1), (100, 60, 1), (20, 100, 2)] {
            assert!(speed.tell(wish(ceiling, Profile::Balanced, busy), &mut msr));
            assert_eq!(msr.0[&AMD_CONTROL], state, "{ceiling} {busy}");
        }
        let newer = Leaves { extended: 1 << 27, ..zen };
        for (register, value) in [(CPPC_ENABLE, 0), (CPPC_CAPABILITIES, 0xc490_350d), (CPPC_REQUEST, 0)] { msr.0.insert(register, value); }
        let mut speed = Speed::start(&newer, &mut msr);
        assert_eq!((speed.means, speed.lowest, speed.highest, speed.base_mhz), (Means::Cppc, 13, 196, 3600));
        assert!(speed.tell(wish(50, Profile::Balanced, 0), &mut msr));
        assert_eq!(msr.0[&CPPC_REQUEST], 0x8000_0d62);
    }

    #[test]
    fn the_speed_is_told_from_the_counters_alone() {
        let mut msr = fake(&[(PM_ENABLE, 0), (HWP_CAPABILITIES, 0x0408_122e), (APERF, 500), (MPERF, 1000)]);
        let speed = Speed::start(&LAPTOP, &mut msr);
        assert_eq!(speed.counters(&mut msr), Some((500, 1000)));
        assert_eq!(speed.mhz((500, 1000), (500 + 2_000_000, 1000 + 1_000_000)), Some(3600));
        assert_eq!((speed.mhz((5, 5), (5, 5)), speed.mhz((5, 5), (9, 1)), speed.mhz((9, 1), (5, 9))), (None, None, None));
        assert_eq!(Speed { base_mhz: 0, ..speed }.counters(&mut msr), None);
    }

    #[test]
    fn sleep_is_as_deep_as_the_profile_and_the_processor_allow() {
        assert_eq!(Profile::ALL.map(|profile| sleep_hint(&LAPTOP, profile)), [Some(0x60), Some(0x20), None]);
        for shallow in [Leaves { power: 0, ..LAPTOP }, Leaves { leaf5: [0, LAPTOP.leaf5[1]], ..LAPTOP }, Leaves { leaf5: [3, 0x20], ..LAPTOP }, Leaves { leaf1: [LAPTOP.leaf1[0], 0], ..LAPTOP }] {
            assert_eq!(sleep_hint(&shallow, Profile::Saver), None);
        }
    }

    #[test]
    fn a_wish_goes_over_in_one_number() {
        for profile in Profile::ALL {
            let some = wish(70, profile, 33);
            assert_eq!(Wish::unpack(some.pack()), Some(some));
        }
        assert_eq!((Wish::unpack(0), Wish::unpack(1 << 24 | 3 << 16)), (None, None));
    }
}
