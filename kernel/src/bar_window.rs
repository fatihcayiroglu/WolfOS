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

use core::cell::Cell;
use core::ptr::read_volatile;
use limine::memmap::Entry;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::driver_security::MmioRead32;
use crate::iommu_detect::{TableAllocator, aperture_is_not_ram, pat_uc_mapping_supported};

/// Dedicated BAR slot; distinct from the detection, ECAM, TPM, smoke and
/// LAPIC slots. An occupied slot refuses the read.
pub const BAR_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0040_0000;
const PAGE_BYTES: u64 = 4096;

/// Why a dword was not read. Every variant except
/// [`BarWindowError::Rollback`] leaves the page tables as they were.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
/// page-table writer and the slot is not shared.
pub fn read_u32(hhdm: u64, entries: &[&Entry], physical: u64) -> Result<u32, BarWindowError> {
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
    let offset = physical - page_base;
    if !aperture_is_not_ram(page_base, PAGE_BYTES, entries) {
        return Err(BarWindowError::OverlapsRam);
    }
    let (cr3_frame, _) = Cr3::read();
    let (Some(pml4_va), Ok(hhdm_va)) = (
        hhdm.checked_add(cr3_frame.start_address().as_u64())
            .and_then(|address| VirtAddr::try_new(address).ok()),
        VirtAddr::try_new(hhdm),
    ) else {
        return Err(BarWindowError::InvalidCr3);
    };
    // SAFETY: CR3 is the live root, reachable through Limine's HHDM; only
    // the BSP runs and it is the sole page-table writer at this point.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    let mut mapper = unsafe { OffsetPageTable::new(pml4, hhdm_va) };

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
#[allow(dead_code)]
pub(crate) struct KernelMmioRead<'a> {
    hhdm: u64,
    entries: &'a [&'a Entry],
    rollback: Cell<bool>,
    reads: Cell<u32>,
}

#[allow(dead_code)]
impl<'a> KernelMmioRead<'a> {
    pub(crate) fn new(hhdm: u64, entries: &'a [&'a Entry]) -> Self {
        Self { hhdm, entries, rollback: Cell::new(false), reads: Cell::new(0) }
    }

    /// Whether a mapping failed to come down. Nothing may run after that.
    pub(crate) fn rolled_back(&self) -> bool {
        self.rollback.get()
    }

    /// Dwords actually read from a device.
    pub(crate) fn reads(&self) -> u32 {
        self.reads.get()
    }
}

impl MmioRead32 for KernelMmioRead<'_> {
    fn read_u32(&self, physical: u64) -> Option<u32> {
        if self.rollback.get() {
            return None;
        }
        match read_u32(self.hhdm, self.entries, physical) {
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
