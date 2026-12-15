//! Supervisor readback of a driver's configured registers (ADR-0192).
//!
//! The registers-configured step of a driver's init (and its teardown)
//! is recorded only after the supervisor itself reads the registers the
//! driver names, through a memory window the driver holds a live lease
//! for, and that window is one of the function's own memory BARs as the
//! supervisor decodes them from configuration space.
//!
//! What this proves: the named registers of this function hold the
//! named values when the supervisor reads them, twice, with no change.
//! What it does not prove: that those values are the right ones for the
//! device. The expectations come from the driver; this closes only the
//! "the driver said it was done" gap, not the "the driver is correct" one.
//!
//! No writes. BARs are never sized (sizing writes all ones): the upper
//! bound on the window comes from alignment instead. A memory BAR's
//! size is a power of two and its base is aligned to that size (QEMU
//! 8.2.2 `pci_register_bar` asserts `is_power_of_2(size)` and makes the
//! bits below the size read-only zero), so the BAR can be no larger
//! than the lowest set bit of its base. Every read stays below that
//! bound and below the leased length, so it cannot reach another
//! function's registers.
//!
//! Encodings (Linux 6.12 `pci_regs.h`, QEMU 8.2.2
//! `standard-headers/linux/pci_regs.h`, which agree):
//! `PCI_COMMAND_MEMORY` 0x2, `PCI_HEADER_TYPE` 0x0e masked 0x7f with
//! `PCI_HEADER_TYPE_NORMAL` 0, `PCI_BASE_ADDRESS_0` 0x10,
//! `PCI_BASE_ADDRESS_SPACE_IO` 0x01, `PCI_BASE_ADDRESS_MEM_TYPE_MASK`
//! 0x06 with `_TYPE_32` 0x00 and `_TYPE_64` 0x04,
//! `PCI_BASE_ADDRESS_MEM_MASK` ~0x0f.

use super::group_audit::PciConfigRead;

const CONFIG_ID: u8 = 0x00;
const CONFIG_COMMAND: u8 = 0x04;
/// The dword holding `PCI_HEADER_TYPE` (byte 0x0e) in bits 16..24.
const CONFIG_HEADER_DWORD: u8 = 0x0c;
const CONFIG_BAR0: u8 = 0x10;
const NORMAL_BARS: u8 = 6;
const COMMAND_MEMORY: u32 = 0x2;
const HEADER_TYPE_MASK: u32 = 0x7f;
const HEADER_TYPE_NORMAL: u32 = 0;
const BAR_SPACE_IO: u32 = 0x01;
const BAR_MEM_TYPE_MASK: u32 = 0x06;
const BAR_MEM_TYPE_32: u32 = 0x00;
const BAR_MEM_TYPE_64: u32 = 0x04;
const BAR_MEM_MASK: u32 = !0x0f;

/// The most registers one confirmation may name.
pub(crate) const MAX_REGISTER_CHECKS: usize = 8;

/// One 32-bit register of the window and the bits it must hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RegisterCheck {
    /// Byte offset from the window base; a multiple of four.
    pub offset: u64,
    /// The bits that are compared; never zero.
    pub mask: u32,
    /// The value those bits must hold; no bit outside `mask`.
    pub expected: u32,
}

/// A 32-bit read of physical memory-mapped I/O. `None` when the address
/// cannot be reached (no mapping, refused mapping).
pub(crate) trait MmioRead32 {
    fn read_u32(&self, physical: u64) -> Option<u32>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RegisterRefusal {
    /// No registers named: an empty check proves nothing.
    NoChecks,
    /// More than [`MAX_REGISTER_CHECKS`] registers named.
    TooManyChecks,
    /// Check `index` is unaligned, has an empty mask, expects bits
    /// outside its mask, or reaches past the window.
    CheckInvalid { index: usize },
    /// The function is absent, not a normal (type 0) header, or its
    /// identity or command register read back inconsistently.
    ConfigUnreadable,
    /// Memory Space Enable is clear: the function decodes no memory.
    MemoryDecodeOff,
    /// The window's base is not one of this function's memory BARs.
    WindowNotOwnBar,
    /// Check `index`'s register could not be read.
    Unreadable { index: usize },
    /// Check `index`'s compared bits changed between the two reads.
    Unstable { index: usize },
    /// Check `index`'s compared bits do not hold the expected value.
    Mismatch { index: usize, read: u32 },
}

/// The base addresses of this function's memory BARs, decoded without
/// sizing. I/O BARs, reserved memory types, a 64-bit BAR in the last
/// slot and zero bases are `None`.
pub(super) fn memory_bar_bases(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<[Option<u64>; NORMAL_BARS as usize], RegisterRefusal> {
    if device >= 32 || function >= 8 {
        return Err(RegisterRefusal::ConfigUnreadable);
    }
    let id = config.read_u32(segment, bus, device, function, CONFIG_ID);
    if id == u32::MAX || id & 0xffff == 0xffff {
        return Err(RegisterRefusal::ConfigUnreadable);
    }
    let header = config.read_u32(segment, bus, device, function, CONFIG_HEADER_DWORD);
    if header == u32::MAX || (header >> 16) & HEADER_TYPE_MASK != HEADER_TYPE_NORMAL {
        return Err(RegisterRefusal::ConfigUnreadable);
    }
    let mut bases = [None; NORMAL_BARS as usize];
    let mut index = 0u8;
    while index < NORMAL_BARS {
        let low = config.read_u32(segment, bus, device, function, CONFIG_BAR0 + 4 * index);
        if low == u32::MAX {
            return Err(RegisterRefusal::ConfigUnreadable);
        }
        if low & BAR_SPACE_IO != 0 {
            index += 1;
            continue;
        }
        match low & BAR_MEM_TYPE_MASK {
            BAR_MEM_TYPE_32 => {
                let base = u64::from(low & BAR_MEM_MASK);
                bases[usize::from(index)] = (base != 0).then_some(base);
                index += 1;
            }
            BAR_MEM_TYPE_64 if index + 1 < NORMAL_BARS => {
                let high = config.read_u32(segment, bus, device, function, CONFIG_BAR0 + 4 * (index + 1));
                let base = (u64::from(high) << 32) | u64::from(low & BAR_MEM_MASK);
                bases[usize::from(index)] = (base != 0).then_some(base);
                index += 2;
            }
            _ => index += 1,
        }
    }
    // Identity must still read the same: a function that vanished or was
    // replaced during the walk proves nothing.
    if config.read_u32(segment, bus, device, function, CONFIG_ID) != id {
        return Err(RegisterRefusal::ConfigUnreadable);
    }
    Ok(bases)
}

/// The largest a memory BAR based at `base` can be: its lowest set bit.
const fn alignment_bound(base: u64) -> u64 {
    base & base.wrapping_neg()
}

/// Reads every check through `mmio`, twice, after confirming the window
/// `[window_base, window_base + window_length)` is one of the function's
/// own memory BARs with memory decoding on. Checks are validated before
/// any register is read.
#[allow(clippy::too_many_arguments)]
pub(super) fn verify_registers(
    config: &impl PciConfigRead,
    mmio: &impl MmioRead32,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
    window_base: u64,
    window_length: u64,
    checks: &[RegisterCheck],
) -> Result<(), RegisterRefusal> {
    if checks.is_empty() {
        return Err(RegisterRefusal::NoChecks);
    }
    if checks.len() > MAX_REGISTER_CHECKS {
        return Err(RegisterRefusal::TooManyChecks);
    }
    let limit = window_length.min(alignment_bound(window_base));
    for (index, check) in checks.iter().enumerate() {
        let in_window = check.offset.checked_add(4).is_some_and(|end| end <= limit);
        if check.offset & 3 != 0 || check.mask == 0 || check.expected & !check.mask != 0 || !in_window {
            return Err(RegisterRefusal::CheckInvalid { index });
        }
    }
    let bases = memory_bar_bases(config, segment, bus, device, function)?;
    let command = config.read_u32(segment, bus, device, function, CONFIG_COMMAND);
    if command == u32::MAX || command & 0xffff == 0xffff {
        return Err(RegisterRefusal::ConfigUnreadable);
    }
    if command & COMMAND_MEMORY == 0 {
        return Err(RegisterRefusal::MemoryDecodeOff);
    }
    if window_base == 0 || !bases.iter().flatten().any(|&base| base == window_base) {
        return Err(RegisterRefusal::WindowNotOwnBar);
    }
    for (index, check) in checks.iter().enumerate() {
        let address = window_base
            .checked_add(check.offset)
            .ok_or(RegisterRefusal::CheckInvalid { index })?;
        let first = mmio.read_u32(address).ok_or(RegisterRefusal::Unreadable { index })?;
        let second = mmio.read_u32(address).ok_or(RegisterRefusal::Unreadable { index })?;
        if (first ^ second) & check.mask != 0 {
            return Err(RegisterRefusal::Unstable { index });
        }
        if first & check.mask != check.expected {
            return Err(RegisterRefusal::Mismatch { index, read: first });
        }
    }
    Ok(())
}

/// The value QEMU 8.2.2's EDU device serves at BAR0 offset 0x00
/// (`hw/misc/edu.c`, `edu_mmio_read`, case 0x00).
#[cfg(feature = "qemu-iommu-smoke")]
const QEMU_EDU_IDENTIFICATION: u32 = 0x0100_00ed;

/// Config reads through legacy mechanism #1 only. No extended space is
/// reachable, which the readback never asks for.
#[cfg(feature = "qemu-iommu-smoke")]
struct LegacyConfig;

#[cfg(feature = "qemu-iommu-smoke")]
impl PciConfigRead for LegacyConfig {
    type Port = crate::ecam_window::MappedFunction;

    fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
        if segment != 0 || device >= 32 || function >= 8 || offset & 3 != 0 {
            return u32::MAX;
        }
        crate::pci::legacy_read_u32(crate::pci::PciAddress { bus, device, function }, offset)
    }

    fn with_port<R>(
        &self,
        _segment: u16,
        _bus: u8,
        _device: u8,
        _function: u8,
        _check: impl FnOnce(&Self::Port) -> R,
    ) -> Option<R> {
        None
    }
}

/// One mapped 4 KiB page of a memory BAR. Reads outside the page, or
/// unaligned, are refused; every read is counted.
#[cfg(feature = "qemu-iommu-smoke")]
struct MappedPage {
    physical: u64,
    mapped: *const u8,
    reads: core::cell::Cell<u32>,
}

#[cfg(feature = "qemu-iommu-smoke")]
impl MmioRead32 for MappedPage {
    fn read_u32(&self, physical: u64) -> Option<u32> {
        let offset = physical.checked_sub(self.physical)?;
        if offset > 0x1000 - 4 || offset & 3 != 0 {
            return None;
        }
        self.reads.set(self.reads.get() + 1);
        // SAFETY: the caller mapped this page uncached, with no alias, for
        // the whole call; the offset stays inside it and is aligned.
        Some(u32::from_le(unsafe { self.mapped.add(offset as usize).cast::<u32>().read_volatile() }))
    }
}

/// What the QEMU EDU readback stage measured.
#[cfg(feature = "qemu-iommu-smoke")]
pub(crate) struct EduReadback {
    pub decode_off_refused: bool,
    pub matched: bool,
    pub mismatch_refused: bool,
    pub foreign_window_refused: bool,
    pub overlong_refused: bool,
    pub mmio_reads: u32,
}

/// QEMU-only (ADR-0192): runs `verify_registers` against EDU's BAR0. The
/// caller has mapped exactly the first page of BAR0 at `mapped`, and calls
/// `set_decode(false)` / `set_decode(true)` to turn Memory Space Enable off
/// and on (returning whether the write read back). Nothing here writes a
/// device register.
#[cfg(feature = "qemu-iommu-smoke")]
pub(crate) fn qemu_edu_readback(
    bus: u8,
    device: u8,
    function: u8,
    bar0: u64,
    mapped: *const u8,
    mut set_decode: impl FnMut(bool) -> bool,
) -> Option<EduReadback> {
    let page = MappedPage { physical: bar0, mapped, reads: core::cell::Cell::new(0) };
    let verify = |base: u64, length: u64, checks: &[RegisterCheck]| {
        verify_registers(&LegacyConfig, &page, 0, bus, device, function, base, length, checks)
    };
    let identification = [RegisterCheck { offset: 0, mask: u32::MAX, expected: QEMU_EDU_IDENTIFICATION }];
    let wrong = [RegisterCheck { offset: 0, mask: u32::MAX, expected: QEMU_EDU_IDENTIFICATION ^ 1 }];
    let beyond = [RegisterCheck { offset: 0x1000, mask: u32::MAX, expected: QEMU_EDU_IDENTIFICATION }];

    if !set_decode(false) {
        return None;
    }
    let decode_off_refused = verify(bar0, 0x1000, &identification) == Err(RegisterRefusal::MemoryDecodeOff)
        && page.reads.get() == 0;
    if !set_decode(true) {
        return None;
    }
    let matched = verify(bar0, 0x1000, &identification) == Ok(());
    let mismatch_refused = verify(bar0, 0x1000, &wrong)
        == Err(RegisterRefusal::Mismatch { index: 0, read: QEMU_EDU_IDENTIFICATION });
    let before = page.reads.get();
    let foreign_window_refused = verify(bar0 + 0x1000, 0x1000, &identification) == Err(RegisterRefusal::WindowNotOwnBar);
    let overlong_refused = verify(bar0, 0x1000, &beyond) == Err(RegisterRefusal::CheckInvalid { index: 0 });
    let untouched = page.reads.get() == before;
    Some(EduReadback {
        decode_off_refused,
        matched,
        mismatch_refused,
        foreign_window_refused: foreign_window_refused && untouched,
        overlong_refused: overlong_refused && untouched,
        mmio_reads: page.reads.get(),
    })
}

#[cfg(test)]
pub(crate) mod fake {
    use super::MmioRead32;
    use core::cell::Cell;

    /// Registers at fixed physical addresses; anything else is
    /// unreachable. `after_first` serves a second value from the read
    /// after the first one, for registers that change under the reader.
    pub(crate) struct FakeMmio {
        pub registers: &'static [(u64, u32)],
        pub after_first: Option<(u64, u32)>,
        pub reads: Cell<u32>,
        pub touched: Cell<u64>,
    }

    impl FakeMmio {
        pub(crate) const fn new(registers: &'static [(u64, u32)]) -> Self {
            Self { registers, after_first: None, reads: Cell::new(0), touched: Cell::new(0) }
        }
    }

    impl MmioRead32 for FakeMmio {
        fn read_u32(&self, physical: u64) -> Option<u32> {
            let reads = self.reads.get();
            self.reads.set(reads + 1);
            self.touched.set(self.touched.get().max(physical));
            if let Some((address, later)) = self.after_first {
                if address == physical && reads >= 1 {
                    return Some(later);
                }
            }
            self.registers.iter().find(|(address, _)| *address == physical).map(|(_, value)| *value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeMmio;
    use super::super::group_audit::fake::{FakeConfig, FakeFunction, FakePort};
    use super::*;
    use core::cell::Cell;

    /// A function replaced under the walk: the identity dword reads
    /// `later` from its second read on.
    struct Replaced<'a> {
        inner: &'a FakeConfig,
        later: u32,
        id_reads: Cell<u32>,
    }

    impl PciConfigRead for Replaced<'_> {
        type Port = FakePort;

        fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            if offset == CONFIG_ID {
                let reads = self.id_reads.get();
                self.id_reads.set(reads + 1);
                if reads >= 1 {
                    return self.later;
                }
            }
            self.inner.read_u32(segment, bus, device, function, offset)
        }

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            check: impl FnOnce(&FakePort) -> R,
        ) -> Option<R> {
            self.inner.with_port(segment, bus, device, function, check)
        }
    }

    const BASE: u64 = 0xfebf_0000;
    /// A 64-bit BAR above 4 GiB in slots 2 and 3.
    const HIGH: u64 = 0x0000_0010_0000_0000;
    const BARS: &[(u16, u32)] = &[
        (0x10, 0xfebf_0000),
        (0x14, 0x0000_c001),
        (0x18, 0x0000_000c),
        // The upper half, read alone, would look like a 32-bit BAR at 0x10.
        (0x1c, 0x0000_0010),
        (0x20, 0x0000_0002),
    ];

    fn function(command: u32) -> FakeFunction {
        let mut function = FakeFunction::endpoint(0, 3, 0, 0);
        function.command = command;
        function.overrides = BARS;
        function
    }

    fn check(offset: u64, mask: u32, expected: u32) -> RegisterCheck {
        RegisterCheck { offset, mask, expected }
    }

    fn verify(
        config: &FakeConfig,
        mmio: &FakeMmio,
        base: u64,
        length: u64,
        checks: &[RegisterCheck],
    ) -> Result<(), RegisterRefusal> {
        verify_registers(config, mmio, 0, 3, 0, 0, base, length, checks)
    }

    #[test]
    fn bars_decode_32_and_64_bit_memory_and_skip_io_and_reserved() {
        let config = FakeConfig::new(&[function(0x2)]);
        assert_eq!(
            memory_bar_bases(&config, 0, 3, 0, 0),
            Ok([Some(BASE), None, Some(HIGH), None, None, None]),
        );
        // A bridge (type 1) and an absent function are refused.
        let mut bridge = function(0x2);
        bridge.header = 1 << 16;
        assert_eq!(memory_bar_bases(&FakeConfig::new(&[bridge]), 0, 3, 0, 0), Err(RegisterRefusal::ConfigUnreadable));
        assert_eq!(memory_bar_bases(&config, 0, 3, 1, 0), Err(RegisterRefusal::ConfigUnreadable));
        assert_eq!(memory_bar_bases(&config, 0, 3, 32, 0), Err(RegisterRefusal::ConfigUnreadable));
        // Out-of-range numbers are refused even where something answers.
        let mut beyond = FakeFunction::endpoint(0, 3, 32, 0);
        beyond.overrides = BARS;
        assert_eq!(memory_bar_bases(&FakeConfig::new(&[beyond]), 0, 3, 32, 0), Err(RegisterRefusal::ConfigUnreadable));
        let mut beyond = FakeFunction::endpoint(0, 3, 0, 8);
        beyond.overrides = BARS;
        assert_eq!(memory_bar_bases(&FakeConfig::new(&[beyond]), 0, 3, 0, 8), Err(RegisterRefusal::ConfigUnreadable));
        // A function replaced while its BARs were read proves nothing.
        let replaced = Replaced { inner: &config, later: 0x5678_8086, id_reads: Cell::new(0) };
        assert_eq!(memory_bar_bases(&replaced, 0, 3, 0, 0), Err(RegisterRefusal::ConfigUnreadable));
        assert_eq!(replaced.id_reads.get(), 2);
        let mmio = FakeMmio::new(&[]);
        let replaced = Replaced { inner: &config, later: u32::MAX, id_reads: Cell::new(0) };
        assert_eq!(verify_registers(&replaced, &mmio, 0, 3, 0, 0, BASE, 0x1000, &[check(0, 1, 1)]), Err(RegisterRefusal::ConfigUnreadable));
        assert_eq!(mmio.reads.get(), 0);
        // Vendor 0xffff is no function, whatever the device id reads.
        let mut vendorless = function(0x2);
        vendorless.id = 0x1234_ffff;
        assert_eq!(memory_bar_bases(&FakeConfig::new(&[vendorless]), 0, 3, 0, 0), Err(RegisterRefusal::ConfigUnreadable));
        // A 64-bit type in the last slot has no upper half and is no window.
        let mut last = function(0x2);
        last.overrides = &[(0x24, 0xfe00_0004)];
        assert_eq!(memory_bar_bases(&FakeConfig::new(&[last]), 0, 3, 0, 0), Ok([None; 6]));
        // A multi-function header (bit 7 of the type byte) is still type 0.
        let mut multi = function(0x2);
        multi.header = 0x80 << 16;
        assert_eq!(memory_bar_bases(&FakeConfig::new(&[multi]), 0, 3, 0, 0).unwrap()[0], Some(BASE));
    }

    #[test]
    fn registers_that_hold_the_values_confirm() {
        static REGS: &[(u64, u32)] = &[(0xfebf_0000, 0x0000_0001), (0xfebf_0014, 0x00a5_0046)];
        let config = FakeConfig::new(&[function(0x2)]);
        let mmio = FakeMmio::new(REGS);
        let checks = [check(0, 0x1, 0x1), check(0x14, 0x00ff_0000, 0x00a5_0000)];
        assert_eq!(verify(&config, &mmio, BASE, 0x1000, &checks), Ok(()));
        assert_eq!(mmio.reads.get(), 4);
        // The 64-bit BAR is a window too.
        static HIGH_REGS: &[(u64, u32)] = &[(0x0000_0010_0000_0100, 7)];
        let high = FakeMmio::new(HIGH_REGS);
        assert_eq!(verify(&config, &high, HIGH, 0x1000, &[check(0x100, 0xf, 7)]), Ok(()));
    }

    #[test]
    fn checks_are_validated_before_any_read() {
        let config = FakeConfig::new(&[function(0x2)]);
        let mmio = FakeMmio::new(&[]);
        assert_eq!(verify(&config, &mmio, BASE, 0x1000, &[]), Err(RegisterRefusal::NoChecks));
        let nine = [check(0, 1, 1); MAX_REGISTER_CHECKS + 1];
        assert_eq!(verify(&config, &mmio, BASE, 0x1000, &nine), Err(RegisterRefusal::TooManyChecks));
        for (bad, why) in [
            (check(2, 1, 1), "unaligned"),
            (check(0, 0, 0), "empty mask"),
            (check(0, 0x1, 0x3), "bits outside the mask"),
            (check(0xffc, 1, 1), "past the leased length"),
            (check(u64::MAX - 3, 1, 1), "overflow"),
        ] {
            let checks = [check(0, 1, 1), bad];
            assert_eq!(
                verify(&config, &mmio, BASE, 0xffc, &checks),
                Err(RegisterRefusal::CheckInvalid { index: 1 }),
                "{why}",
            );
        }
        assert_eq!(mmio.reads.get(), 0);
        assert_eq!(config.command_reads[0].get(), 0);
    }

    #[test]
    fn a_long_lease_cannot_reach_past_the_bars_alignment() {
        // 0xfebf_0000 is 64 KiB aligned: the BAR is at most 64 KiB, so a
        // 1 MiB lease still stops at 0x1_0000.
        let config = FakeConfig::new(&[function(0x2)]);
        let mmio = FakeMmio::new(&[]);
        assert_eq!(
            verify(&config, &mmio, BASE, 0x10_0000, &[check(0x1_0000, 1, 1)]),
            Err(RegisterRefusal::CheckInvalid { index: 0 }),
        );
        static LAST: &[(u64, u32)] = &[(0xfebf_fffc, 1)];
        let last = FakeMmio::new(LAST);
        assert_eq!(verify(&config, &last, BASE, 0x10_0000, &[check(0xfffc, 1, 1)]), Ok(()));
        assert_eq!(last.touched.get(), 0xfebf_fffc);
    }

    #[test]
    fn only_the_functions_own_decoding_bars_are_windows() {
        let mmio = FakeMmio::new(&[]);
        let on = FakeConfig::new(&[function(0x2)]);
        // Another device's range, and an address inside the BAR but not its base.
        assert_eq!(verify(&on, &mmio, 0xfec0_0000, 0x1000, &[check(0, 1, 1)]), Err(RegisterRefusal::WindowNotOwnBar));
        assert_eq!(verify(&on, &mmio, BASE + 0x1000, 0x1000, &[check(0, 1, 1)]), Err(RegisterRefusal::WindowNotOwnBar));
        // The I/O BAR's value is not a memory window.
        assert_eq!(verify(&on, &mmio, 0xc000, 0x40, &[check(0, 1, 1)]), Err(RegisterRefusal::WindowNotOwnBar));
        // Base 0 bounds every window to nothing, so its checks are refused
        // before config space is read at all.
        assert_eq!(verify(&on, &mmio, 0, 0x1000, &[check(0, 1, 1)]), Err(RegisterRefusal::CheckInvalid { index: 0 }));
        // Memory Space Enable clear: nothing is read.
        let off = FakeConfig::new(&[function(0x0)]);
        assert_eq!(verify(&off, &mmio, BASE, 0x1000, &[check(0, 1, 1)]), Err(RegisterRefusal::MemoryDecodeOff));
        let unreadable = FakeConfig::new(&[function(0xffff)]);
        assert_eq!(verify(&unreadable, &mmio, BASE, 0x1000, &[check(0, 1, 1)]), Err(RegisterRefusal::ConfigUnreadable));
        assert_eq!(mmio.reads.get(), 0);
    }

    #[test]
    fn unreadable_changing_and_wrong_registers_refuse() {
        let config = FakeConfig::new(&[function(0x2)]);
        static REGS: &[(u64, u32)] = &[(0xfebf_0000, 0x8000_0001), (0xfebf_0004, 0x10)];
        let mmio = FakeMmio::new(REGS);
        assert_eq!(
            verify(&config, &mmio, BASE, 0x1000, &[check(0, 1, 1), check(8, 1, 1)]),
            Err(RegisterRefusal::Unreadable { index: 1 }),
        );
        assert_eq!(
            verify(&config, &mmio, BASE, 0x1000, &[check(4, 0xff, 0x11)]),
            Err(RegisterRefusal::Mismatch { index: 0, read: 0x10 }),
        );
        // Bits outside the mask may change; compared bits may not.
        let mut moving = FakeMmio::new(REGS);
        moving.after_first = Some((0xfebf_0000, 0x0000_0001));
        assert_eq!(verify(&config, &moving, BASE, 0x1000, &[check(0, 0x1, 0x1)]), Ok(()));
        let mut flipping = FakeMmio::new(REGS);
        flipping.after_first = Some((0xfebf_0000, 0x8000_0000));
        assert_eq!(
            verify(&config, &flipping, BASE, 0x1000, &[check(0, 0x1, 0x1)]),
            Err(RegisterRefusal::Unstable { index: 0 }),
        );
    }
}
