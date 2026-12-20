//! Read-only PCIe enhanced configuration (ECAM) window (ADR-0128).
//!
//! One function's 4 KiB configuration page, inside a region the firmware
//! declared in MCFG, is mapped at a dedicated slot as supervisor-only,
//! read-only, non-executable and uncached, read through
//! [`ExtConfigRead`], then unmapped and checked gone before the call
//! returns. Nothing here writes configuration space: there is no write
//! path, and the mapping has no WRITABLE bit, so a stray store faults.
//! The window never outlives the closure that reads it.

use core::ptr::read_volatile;
use limine::memmap::Entry;
use x86_64::structures::paging::{
    Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::acpi_tables::McfgSummary;
use crate::driver_security::pcie_acs::ExtConfigRead;
use crate::iommu_detect::{TableAllocator, aperture_is_not_ram, pat_uc_mapping_supported};

/// Dedicated ECAM slot; distinct from the detection, smoke and LAPIC slots.
pub const ECAM_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0020_0000;
const PAGE_BYTES: u64 = 4096;

/// Why a function's window was not opened. Every variant except
/// [`EcamError::Rollback`] leaves the page tables as they were.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EcamError {
    InterruptsEnabled,
    PatNotUncached,
    /// No MCFG region covers this segment and bus.
    NoRegion,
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

/// A function's configuration page while it is mapped. It cannot be
/// built outside [`with_function`] and cannot escape its closure.
pub struct MappedFunction {
    _private: (),
}

impl ExtConfigRead for MappedFunction {
    fn read_u32(&self, offset: u16) -> u32 {
        // Out-of-page or misaligned offsets read as absent, which every
        // caller treats as a refusal.
        if u64::from(offset) >= PAGE_BYTES || !offset.is_multiple_of(4) {
            return u32::MAX;
        }
        // SAFETY: while `self` exists the page at ECAM_VIRTUAL_ADDRESS is
        // mapped read-only, UC and NX to this function's ECAM page; the
        // offset is in bounds and dword aligned.
        unsafe { read_volatile((ECAM_VIRTUAL_ADDRESS + u64::from(offset)) as *const u32) }
    }
}

/// Map one function's ECAM page, run `read` on it, and unmap it.
///
/// Boot processor only, with interrupts disabled: it is the sole
/// page-table writer and the slot is not shared. The caller must hold no
/// mapper over the live page tables while it calls this (the rules of
/// `crate::paging::live_mapper`); this is not checked by the compiler.
pub fn with_function<R>(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: &McfgSummary,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
    read: impl FnOnce(&MappedFunction) -> R,
) -> Result<R, EcamError> {
    if x86_64::instructions::interrupts::are_enabled() {
        return Err(EcamError::InterruptsEnabled);
    }
    if !pat_uc_mapping_supported() {
        return Err(EcamError::PatNotUncached);
    }
    let physical = mcfg
        .region_for(segment, bus)
        .and_then(|region| region.config_address(segment, bus, device, function, 0))
        .ok_or(EcamError::NoRegion)?;
    if !aperture_is_not_ram(physical, PAGE_BYTES, entries) {
        return Err(EcamError::OverlapsRam);
    }
    // SAFETY: interrupts are disabled (checked above) and only the BSP
    // changes the page tables; holding no other mapper is this function's
    // documented caller obligation.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return Err(EcamError::InvalidCr3);
    };

    let alias = hhdm
        .checked_add(physical)
        .and_then(|address| VirtAddr::try_new(address).ok())
        .ok_or(EcamError::HhdmAliasOutOfRange)?;
    if mapper.translate_addr(alias).is_some() {
        return Err(EcamError::CacheableAlias);
    }
    let slot = VirtAddr::new(ECAM_VIRTUAL_ADDRESS);
    if mapper.translate_addr(slot).is_some() {
        return Err(EcamError::SlotOccupied);
    }

    // Read-only, supervisor-only, NX and uncached (PCD|PWT -> PAT entry 3).
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let page = Page::<Size4KiB>::containing_address(slot);
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(physical));
    // SAFETY: the slot is vacant, the frame is one function's page inside
    // a firmware-declared ECAM region outside every RAM/firmware/framebuffer
    // range, and it has no HHDM alias. BSP only, interrupts disabled.
    let mapped = match unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) } {
        Ok(flush) => {
            flush.flush();
            true
        }
        Err(_) => false,
    };
    let translated =
        mapped && mapper.translate_addr(slot).map(|address| address.as_u64()) == Some(physical);
    let result = translated.then(|| read(&MappedFunction { _private: () }));

    let mut restored = true;
    if mapped {
        match mapper.unmap(page) {
            Ok((frame, flush)) => {
                flush.flush();
                restored &= frame.start_address().as_u64() == physical;
            }
            Err(_) => restored = false,
        }
    }
    restored &= mapper.translate_addr(slot).is_none();
    if !restored {
        return Err(EcamError::Rollback);
    }
    result.ok_or(EcamError::MappingFailed)
}

/// The segment scanner's reader over ECAM (ADR-0321): each function's
/// identity dwords through its own transient window.
pub struct EcamWords<'a> {
    pub hhdm: u64,
    pub entries: &'a [&'a Entry],
    pub mcfg: &'a McfgSummary,
}

impl crate::pci_segments::FunctionWords for EcamWords<'_> {
    fn words(
        &mut self,
        segment: u16,
        bus: u8,
        device: u8,
        function: u8,
    ) -> Result<crate::pci_segments::Words, crate::pci_segments::Fault> {
        use crate::driver_security::pcie_acs::ExtConfigRead;
        use crate::pci_segments::{Fault, Words};
        match with_function(self.hhdm, self.entries, self.mcfg, segment, bus, device, function, |window| Words {
            id: window.read_u32(0x00),
            class_rev: window.read_u32(0x08),
            header: window.read_u32(0x0c),
            buses: window.read_u32(0x18),
            subsystem: window.read_u32(0x2c),
        }) {
            Ok(words) => Ok(words),
            Err(EcamError::Rollback) => Err(Fault::Rollback),
            Err(_) => Err(Fault::Unreadable),
        }
    }
}
