//! Each desktop program's own x87, SSE and, where the CPU has it, AVX
//! registers (ADR-0369).
//!
//! The kernel is built soft-float and never touches these registers, so
//! between a program's slices they still hold that program's values: the
//! kernel saves them into the program's own area when the slice ends and
//! loads that area again before the next slice, on whichever CPU it runs.
//! A new program starts from the architectural initial state, never from
//! whatever the program before it left behind.
//!
//! What is used comes from CPUID alone: FXSAVE needs FXSR, SSE and SSE2
//! (leaf 1 EDX bits 24 to 26); XSAVE needs leaf 1 ECX bit 26 and leaf 0xD
//! reporting x87 and SSE (XCR0 bits 0 and 1); AVX (leaf 1 ECX bit 28,
//! XCR0 bit 2) is added only if leaf 0xD sub-leaf 2 places it inside the
//! area. A CPU without FXSR, SSE and SSE2 keeps the registers switched
//! off (CR0.EM set), so a program that uses them faults rather than sees
//! another program's values. Bit positions: Linux v6.12
//! `processor-flags.h`, `cpufeatures.h` and `fpu/types.h` in the project
//! references, and the `x86_64` crate's register flags.

/// Bytes kept per program: the 512-byte legacy area, the 64-byte XSAVE
/// header and AVX's upper halves at offset 576, with room to spare.
pub const AREA_BYTES: usize = 1024;
/// The legacy FXSAVE area and the XSAVE header that follows it.
const LEGACY_BYTES: u32 = 512;
const HEADER_BYTES: u32 = 64;
/// The x87 control word and MXCSR after reset (FNINIT and the SDM's
/// MXCSR default), at their places in the legacy area.
pub const INIT_FCW: u16 = 0x037f;
pub const INIT_MXCSR: u32 = 0x1f80;
const FCW_AT: usize = 0;
const MXCSR_AT: usize = 24;

/// XCR0 components (Linux `XFEATURE_MASK_FP`, `_SSE`, `_YMM`).
pub const XCR0_X87: u64 = 1 << 0;
pub const XCR0_SSE: u64 = 1 << 1;
pub const XCR0_AVX: u64 = 1 << 2;

/// CPUID leaf 1 feature bits.
const EDX_FXSR: u32 = 1 << 24;
const EDX_SSE: u32 = 1 << 25;
const EDX_SSE2: u32 = 1 << 26;
const ECX_XSAVE: u32 = 1 << 26;
const ECX_AVX: u32 = 1 << 28;

/// The CPUID values the choice rests on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpuid {
    pub max_basic: u32,
    pub leaf1_ecx: u32,
    pub leaf1_edx: u32,
    /// Leaf 0xD sub-leaf 0 EAX and EDX: the XCR0 bits the CPU supports.
    pub xsave_supported: u64,
    /// Leaf 0xD sub-leaf 2 EAX and EBX: AVX's size and offset.
    pub avx_size: u32,
    pub avx_offset: u32,
}

/// How program registers are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// No FXSR, SSE or SSE2: the registers stay switched off.
    Off,
    /// FXSAVE64 and FXRSTOR64 of the legacy area.
    Fxsr,
    /// XSAVE64 and XRSTOR64 of the components in `xcr0`, `bytes` long.
    Xsave { xcr0: u64, bytes: u32 },
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Fxsr => "fxsr",
            Mode::Xsave { xcr0, .. } if xcr0 & XCR0_AVX != 0 => "xsave avx",
            Mode::Xsave { .. } => "xsave",
        }
    }
}

/// What these values allow, never more than the CPU says it has.
pub fn choose(c: &Cpuid) -> Mode {
    let legacy = EDX_FXSR | EDX_SSE | EDX_SSE2;
    if c.max_basic < 1 || c.leaf1_edx & legacy != legacy {
        return Mode::Off;
    }
    if c.leaf1_ecx & ECX_XSAVE == 0 || c.max_basic < 0xd || c.xsave_supported & (XCR0_X87 | XCR0_SSE) != XCR0_X87 | XCR0_SSE {
        return Mode::Fxsr;
    }
    let base = LEGACY_BYTES + HEADER_BYTES;
    let avx_end = c.avx_offset.checked_add(c.avx_size);
    let avx = c.leaf1_ecx & ECX_AVX != 0
        && c.xsave_supported & XCR0_AVX != 0
        && c.avx_size != 0
        && c.avx_offset >= base
        && avx_end.is_some_and(|end| end as usize <= AREA_BYTES);
    match (avx, avx_end) {
        (true, Some(end)) => Mode::Xsave { xcr0: XCR0_X87 | XCR0_SSE | XCR0_AVX, bytes: end },
        _ => Mode::Xsave { xcr0: XCR0_X87 | XCR0_SSE, bytes: base },
    }
}

/// One program's saved registers, in the standard (not compacted) XSAVE
/// layout, which begins with the FXSAVE layout.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub struct Area(pub [u8; AREA_BYTES]);

impl Area {
    /// The initial state: x87 empty with the reset control word, MXCSR at
    /// its default, every vector register zero, and an XSAVE header that
    /// marks every component as in its initial state.
    pub const fn initial() -> Area {
        let mut bytes = [0u8; AREA_BYTES];
        let fcw = INIT_FCW.to_le_bytes();
        bytes[FCW_AT] = fcw[0];
        bytes[FCW_AT + 1] = fcw[1];
        let mxcsr = INIT_MXCSR.to_le_bytes();
        let mut i = 0;
        while i < 4 {
            bytes[MXCSR_AT + i] = mxcsr[i];
            i += 1;
        }
        Area(bytes)
    }
}

const _: () = assert!(core::mem::size_of::<Area>() == AREA_BYTES && core::mem::align_of::<Area>() == 64);

#[cfg(not(test))]
mod cpu {
    use super::*;
    use core::arch::asm;
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    use core::sync::atomic::{AtomicU8, AtomicU64, AtomicU32, Ordering};
    use x86_64::registers::control::{Cr0, Cr0Flags, Cr4, Cr4Flags};

    const UNSET: u8 = 0;
    const OFF: u8 = 1;
    const FXSR: u8 = 2;
    const XSAVE: u8 = 3;
    static MODE: AtomicU8 = AtomicU8::new(UNSET);
    static XCR0: AtomicU64 = AtomicU64::new(0);
    static BYTES: AtomicU32 = AtomicU32::new(0);

    /// This CPU's CPUID values.
    pub fn read() -> Cpuid {
        let max_basic = __cpuid(0).eax;
        if max_basic < 1 {
            return Cpuid { max_basic, ..Cpuid::default() };
        }
        let leaf1 = __cpuid(1);
        let (supported, avx) = if max_basic >= 0xd && leaf1.ecx & ECX_XSAVE != 0 {
            let sub0 = __cpuid_count(0xd, 0);
            let sub2 = __cpuid_count(0xd, 2);
            (u64::from(sub0.edx) << 32 | u64::from(sub0.eax), (sub2.eax, sub2.ebx))
        } else {
            (0, (0, 0))
        };
        Cpuid {
            max_basic,
            leaf1_ecx: leaf1.ecx,
            leaf1_edx: leaf1.edx,
            xsave_supported: supported,
            avx_size: avx.0,
            avx_offset: avx.1,
        }
    }

    /// The mode the BSP chose, once it has.
    pub fn mode() -> Option<Mode> {
        match MODE.load(Ordering::Acquire) {
            OFF => Some(Mode::Off),
            FXSR => Some(Mode::Fxsr),
            XSAVE => Some(Mode::Xsave { xcr0: XCR0.load(Ordering::Relaxed), bytes: BYTES.load(Ordering::Relaxed) }),
            _ => None,
        }
    }

    /// BSP, once: choose from its own CPUID and set it up. APs follow
    /// with `setup_ap`.
    pub fn setup_bsp() -> Mode {
        let chosen = choose(&read());
        let code = match chosen {
            Mode::Off => OFF,
            Mode::Fxsr => FXSR,
            Mode::Xsave { xcr0, bytes } => {
                XCR0.store(xcr0, Ordering::Relaxed);
                BYTES.store(bytes, Ordering::Relaxed);
                XSAVE
            }
        };
        // SAFETY: only the bits `choose` allowed from this CPU's CPUID.
        unsafe { enable(chosen) };
        MODE.store(code, Ordering::Release);
        chosen
    }

    /// An AP: set up the BSP's mode, if this CPU's CPUID gives the same
    /// one. False otherwise: the AP must not run programs.
    pub fn setup_ap() -> bool {
        let Some(mode) = mode() else { return false };
        if choose(&read()) != mode {
            return false;
        }
        // SAFETY: this CPU reports the same features the mode needs.
        unsafe { enable(mode) };
        true
    }

    /// SAFETY: the CPU must have what `mode` uses.
    unsafe fn enable(mode: Mode) {
        // SAFETY: CR0 and CR4 changes below are those the mode allows; no
        // kernel code uses these registers meanwhile.
        unsafe {
            let mut cr0 = Cr0::read();
            let mut cr4 = Cr4::read();
            cr0.remove(Cr0Flags::TASK_SWITCHED);
            match mode {
                Mode::Off => {
                    cr0.insert(Cr0Flags::EMULATE_COPROCESSOR);
                    cr4.remove(Cr4Flags::OSFXSR | Cr4Flags::OSXMMEXCPT_ENABLE | Cr4Flags::OSXSAVE);
                }
                Mode::Fxsr | Mode::Xsave { .. } => {
                    cr0.remove(Cr0Flags::EMULATE_COPROCESSOR);
                    cr0.insert(Cr0Flags::MONITOR_COPROCESSOR | Cr0Flags::NUMERIC_ERROR);
                    cr4.insert(Cr4Flags::OSFXSR | Cr4Flags::OSXMMEXCPT_ENABLE);
                    if matches!(mode, Mode::Fxsr) {
                        cr4.remove(Cr4Flags::OSXSAVE);
                    } else {
                        cr4.insert(Cr4Flags::OSXSAVE);
                    }
                }
            }
            Cr0::write(cr0);
            Cr4::write(cr4);
            if let Mode::Xsave { xcr0, .. } = mode {
                asm!("xsetbv", in("ecx") 0u32, in("eax") xcr0 as u32, in("edx") (xcr0 >> 32) as u32,
                     options(nomem, nostack, preserves_flags));
            }
        }
    }

    /// Load `area` into this CPU's registers before a slice.
    pub fn restore(area: &Area) {
        let at = area.0.as_ptr();
        match MODE.load(Ordering::Acquire) {
            // SAFETY: the area is 64-byte aligned, holds what the same mode
            // saved (or `Area::initial`), and the mode is set up here.
            FXSR => unsafe { asm!("fxrstor64 [{}]", in(reg) at, options(nostack, preserves_flags)) },
            XSAVE => {
                let mask = XCR0.load(Ordering::Relaxed);
                // SAFETY: as above; the header is the CPU's own or zero.
                unsafe {
                    asm!("xrstor64 [{}]", in(reg) at, in("eax") mask as u32, in("edx") (mask >> 32) as u32,
                         options(nostack, preserves_flags))
                }
            }
            _ => {}
        }
    }

    /// Save this CPU's registers into `area` after a slice.
    pub fn save(area: &mut Area) {
        let at = area.0.as_mut_ptr();
        match MODE.load(Ordering::Acquire) {
            // SAFETY: the area is 64-byte aligned and AREA_BYTES long.
            FXSR => unsafe { asm!("fxsave64 [{}]", in(reg) at, options(nostack, preserves_flags)) },
            XSAVE => {
                let mask = XCR0.load(Ordering::Relaxed);
                // SAFETY: as above; `bytes` is at most AREA_BYTES.
                unsafe {
                    asm!("xsave64 [{}]", in(reg) at, in("eax") mask as u32, in("edx") (mask >> 32) as u32,
                         options(nostack, preserves_flags))
                }
            }
            _ => {}
        }
    }
}

#[cfg(not(test))]
pub use cpu::{mode, restore, save, setup_ap, setup_bsp};

#[cfg(test)]
mod tests {
    use super::*;

    fn intel_avx() -> Cpuid {
        Cpuid {
            max_basic: 0xd,
            leaf1_ecx: ECX_XSAVE | ECX_AVX,
            leaf1_edx: EDX_FXSR | EDX_SSE | EDX_SSE2,
            xsave_supported: XCR0_X87 | XCR0_SSE | XCR0_AVX,
            avx_size: 256,
            avx_offset: 576,
        }
    }

    #[test]
    fn avx_is_kept_when_leaf_0xd_places_it_in_the_area() {
        assert_eq!(choose(&intel_avx()), Mode::Xsave { xcr0: 7, bytes: 832 });
        assert_eq!(choose(&intel_avx()).name(), "xsave avx");
    }

    #[test]
    fn nothing_is_enabled_that_cpuid_does_not_report() {
        let mut c = intel_avx();
        c.leaf1_ecx &= !ECX_AVX;
        assert_eq!(choose(&c), Mode::Xsave { xcr0: 3, bytes: 576 });
        let mut c = intel_avx();
        c.xsave_supported = 3;
        assert_eq!(choose(&c), Mode::Xsave { xcr0: 3, bytes: 576 });
        let mut c = intel_avx();
        c.leaf1_ecx = 0;
        assert_eq!(choose(&c), Mode::Fxsr);
        let mut c = intel_avx();
        c.max_basic = 7;
        assert_eq!(choose(&c), Mode::Fxsr);
        for missing in [EDX_FXSR, EDX_SSE, EDX_SSE2] {
            let mut c = intel_avx();
            c.leaf1_edx &= !missing;
            assert_eq!(choose(&c), Mode::Off);
        }
        assert_eq!(choose(&Cpuid::default()), Mode::Off);
    }

    #[test]
    fn avx_that_would_not_fit_or_overlaps_the_header_is_left_off() {
        for (size, offset) in [(256, 960), (256, u32::MAX), (0, 576), (256, 512)] {
            let mut c = intel_avx();
            c.avx_size = size;
            c.avx_offset = offset;
            assert_eq!(choose(&c), Mode::Xsave { xcr0: 3, bytes: 576 }, "size {size} offset {offset}");
        }
    }

    #[test]
    fn a_new_program_starts_from_the_initial_state() {
        let area = Area::initial();
        assert_eq!(u16::from_le_bytes([area.0[0], area.0[1]]), 0x037f);
        assert_eq!(u32::from_le_bytes(area.0[24..28].try_into().unwrap()), 0x1f80);
        // Status, tag, every x87 and XMM register, and the XSAVE header
        // (XSTATE_BV and XCOMP_BV zero: all components initial).
        assert!(area.0[2..24].iter().all(|&b| b == 0));
        assert!(area.0[28..].iter().all(|&b| b == 0));
    }
}
