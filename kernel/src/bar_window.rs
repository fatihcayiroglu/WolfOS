//! Read-only window onto one page of a PCI memory BAR (ADR-0193).
//!
//! The supervisor's register readback (ADR-0192) reads a driver's
//! registers through the function's own memory BAR. This module is the
//! kernel's reader for it. Each read maps the one 4 KiB page that holds
//! the dword at a dedicated slot as supervisor-only, read-only,
//! non-executable and uncached, reads it, then unmaps it and checks that
//! the slot is empty again before returning. There is no write path, and
//! the mapping has no WRITABLE bit, so a stray store faults. The mapping
//! never outlives the read. Mirrors the ECAM window (ADR-0128).

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
use core::cell::{Cell, RefCell};
#[cfg(any(feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
use core::ptr::read_volatile;
#[cfg(any(feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
use limine::memmap::Entry;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
use x86_64::structures::paging::{Mapper, OffsetPageTable, Page, PageTableFlags, PhysFrame, Size4KiB, Translate};
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
use x86_64::{PhysAddr, VirtAddr};

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
use crate::driver_security::MmioRead32;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
use crate::iommu_detect::{TableAllocator, aperture_is_not_ram, pat_uc_mapping_supported};

/// Dedicated BAR slot; distinct from the detection, ECAM, TPM, smoke and
/// LAPIC slots. An occupied slot refuses the read.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
pub const BAR_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0040_0000;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
const PAGE_BYTES: u64 = 4096;

/// Why a dword was not read. Every variant except
/// [`BarWindowError::Rollback`] leaves the page tables as they were.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
pub enum BarWindowError {
    InterruptsEnabled,
    PatNotUncached,
    Unaligned,
    OverlapsRam,
    HhdmAliasOutOfRange,
    /// The page is already reachable through a cacheable HHDM alias.
    CacheableAlias,
    SlotOccupied,
    InvalidCr3,
    MappingFailed,
    /// The slot could not be emptied again. The caller must stop.
    Rollback,
}

/// Read the dword at `physical` through a transient read-only UC mapping.
///
/// Boot processor only, with interrupts disabled: it is the sole
/// page-table writer and the slot is not shared. The caller must hold no
/// mapper over the live page tables while it calls this (the rules of
/// `crate::paging::live_mapper`); this is not checked by the compiler. A
/// caller that holds one uses [`read_u32_through`] instead.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
pub fn read_u32(hhdm: u64, entries: &[&Entry], physical: u64) -> Result<u32, BarWindowError> {
    check(entries, physical)?;
    // SAFETY: interrupts are disabled (checked above) and only the BSP
    // changes the page tables; holding no other mapper is this function's
    // documented caller obligation.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return Err(BarWindowError::InvalidCr3);
    };
    read_mapped(&mut mapper, hhdm, physical)
}

/// [`read_u32`] through the caller's own mapper over the live page tables,
/// for a caller that already holds one: building a second would alias it
/// (ADR-0226). Same checks, same refusals, same order, except that a bad
/// CR3 or HHDM offset was already refused when `mapper` was built. The
/// HHDM offset for the alias checks is the mapper's own, so the two cannot
/// disagree.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub fn read_u32_through(
    mapper: &mut OffsetPageTable<'_>,
    entries: &[&Entry],
    physical: u64,
) -> Result<u32, BarWindowError> {
    check(entries, physical)?;
    let hhdm = mapper.phys_offset().as_u64();
    read_mapped(mapper, hhdm, physical)
}

/// The refusals that come before any page-table access.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
fn check(entries: &[&Entry], physical: u64) -> Result<(), BarWindowError> {
    if x86_64::instructions::interrupts::are_enabled() {
        return Err(BarWindowError::InterruptsEnabled);
    }
    if !pat_uc_mapping_supported() {
        return Err(BarWindowError::PatNotUncached);
    }
    if !physical.is_multiple_of(4) {
        return Err(BarWindowError::Unaligned);
    }
    let page_base = physical & !(PAGE_BYTES - 1);
    if !aperture_is_not_ram(page_base, PAGE_BYTES, entries) {
        return Err(BarWindowError::OverlapsRam);
    }
    Ok(())
}

/// Map, read and unmap, after `check` passed.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
fn read_mapped(mapper: &mut OffsetPageTable<'_>, hhdm: u64, physical: u64) -> Result<u32, BarWindowError> {
    let page_base = physical & !(PAGE_BYTES - 1);
    let offset = physical - page_base;
    let alias = hhdm
        .checked_add(page_base)
        .and_then(|address| VirtAddr::try_new(address).ok())
        .ok_or(BarWindowError::HhdmAliasOutOfRange)?;
    if mapper.translate_addr(alias).is_some() {
        return Err(BarWindowError::CacheableAlias);
    }
    let slot = VirtAddr::new(BAR_VIRTUAL_ADDRESS);
    if mapper.translate_addr(slot).is_some() {
        return Err(BarWindowError::SlotOccupied);
    }

    // Read-only, supervisor-only, NX and uncached (PCD|PWT -> PAT entry 3).
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let page = Page::<Size4KiB>::containing_address(slot);
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(page_base));
    // SAFETY: the slot is vacant, the frame is outside every RAM, firmware
    // and framebuffer range, and it has no HHDM alias. BSP only, interrupts
    // disabled.
    let mapped = match unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) } {
        Ok(flush) => {
            flush.flush();
            true
        }
        Err(_) => false,
    };
    let translated =
        mapped && mapper.translate_addr(slot).map(|address| address.as_u64()) == Some(page_base);
    // SAFETY: while mapped, the slot is this page read-only, UC and NX; the
    // offset is inside the page and dword aligned.
    let value = translated
        .then(|| u32::from_le(unsafe { read_volatile((BAR_VIRTUAL_ADDRESS + offset) as *const u32) }));

    let mut restored = true;
    if mapped {
        match mapper.unmap(page) {
            Ok((frame, flush)) => {
                flush.flush();
                restored &= frame.start_address().as_u64() == page_base;
            }
            Err(_) => restored = false,
        }
    }
    restored &= mapper.translate_addr(slot).is_none();
    if !restored {
        return Err(BarWindowError::Rollback);
    }
    value.ok_or(BarWindowError::MappingFailed)
}

/// The kernel's [`MmioRead32`] for the register readback. A failed
/// unmap stops every later read. The supervisor has no production
/// caller yet (no driver loads), so only the QEMU smoke uses it.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub(crate) struct KernelMmioRead<'a, 'm> {
    hhdm: u64,
    entries: &'a [&'a Entry],
    /// The caller's own mapper, when it holds one; reads go through it
    /// instead of building a second (ADR-0226).
    mapper: Option<RefCell<&'a mut OffsetPageTable<'m>>>,
    rollback: Cell<bool>,
    reads: Cell<u32>,
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl<'a, 'm> KernelMmioRead<'a, 'm> {
    /// Each read goes through `read_u32`, so its caller obligation holds for
    /// as long as this reader is used: no mapper over the live page tables.
    #[cfg(test)]
    pub(crate) fn new(hhdm: u64, entries: &'a [&'a Entry]) -> Self {
        Self { hhdm, entries, mapper: None, rollback: Cell::new(false), reads: Cell::new(0) }
    }

    /// A reader for a caller that holds a mapper over the live page tables:
    /// every read goes through `mapper` (see [`read_u32_through`]).
    pub(crate) fn through(mapper: &'a mut OffsetPageTable<'m>, entries: &'a [&'a Entry]) -> Self {
        Self {
            hhdm: mapper.phys_offset().as_u64(),
            entries,
            mapper: Some(RefCell::new(mapper)),
            rollback: Cell::new(false),
            reads: Cell::new(0),
        }
    }

    /// Whether a mapping failed to come down. Nothing may run after that.
    pub(crate) fn rolled_back(&self) -> bool {
        self.rollback.get()
    }

    /// Dwords actually read from a device.
    #[cfg(test)]
    pub(crate) fn reads(&self) -> u32 {
        self.reads.get()
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl MmioRead32 for KernelMmioRead<'_, '_> {
    #[cfg(any(test, feature = "qemu-iommu-smoke", feature = "pcie-hotplug-smoke"))]
    fn read_u32(&self, physical: u64) -> Option<u32> {
        if self.rollback.get() {
            return None;
        }
        let result = match &self.mapper {
            // One read at a time: nothing here re-enters the reader.
            Some(mapper) => read_u32_through(&mut mapper.borrow_mut(), self.entries, physical),
            None => read_u32(self.hhdm, self.entries, physical),
        };
        match result {
            Ok(value) => {
                self.reads.set(self.reads.get() + 1);
                Some(value)
            }
            Err(BarWindowError::Rollback) => {
                self.rollback.set(true);
                None
            }
            Err(_) => None,
        }
    }
}
