//! PCIe enhanced configuration (ECAM) window (ADR-0128).
//!
//! One function's 4 KiB configuration page, inside a region the firmware
//! declared in MCFG, is mapped at a dedicated slot as supervisor-only,
//! read-only, non-executable and uncached, read through
//! [`ExtConfigRead`], then unmapped and checked gone before the call
//! returns. The mapping has no WRITABLE bit, so a stray store faults.
//! The window never outlives the closure that reads it.
//!
//! The one write: [`enable_root_port_acs`] turns on a root port's ACS
//! controls and nothing else (ADR-0608), through a writable mapping that
//! exists only for that store and its read-back.

use core::ptr::read_volatile;
#[cfg(protected_desktop)]
use core::ptr::write_volatile;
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
    mapped(hhdm, entries, mcfg, (segment, bus, device, function), false, read)
}

/// What [`enable_root_port_acs`] found and did.
#[cfg(protected_desktop)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcsEnabled {
    /// The controls were on already: nothing was written.
    AlreadyOn,
    /// ACS Control was written once and reads back as written.
    Written,
}

/// Turn on the ACS controls an endpoint below this root port needs
/// (ADR-0608): [`acs_enable_plan`] decides, from the page itself, which
/// 16-bit register is written and with what, and the register must then
/// read back exactly that. Nothing else in the page is written. Under the
/// same rules as [`with_function`]; the page is mapped writable only for
/// this call.
#[cfg(protected_desktop)]
pub fn enable_root_port_acs(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: &McfgSummary,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<Result<AcsEnabled, &'static str>, EcamError> {
    use crate::driver_security::pcie_acs::{AcsRefusal, acs_enable_plan};
    mapped(hhdm, entries, mcfg, (0, bus, device, function), true, |page| {
        let plan = acs_enable_plan(page).map_err(|refusal| match refusal {
            AcsRefusal::NoAcs => "root_port_without_acs",
            AcsRefusal::AcsControlsMissing { .. } => "root_port_acs_incomplete",
            AcsRefusal::UnexpectedRole(_) => "not_a_root_port",
            _ => "root_port_unreadable",
        })?;
        let Some(value) = plan.write else { return Ok(AcsEnabled::AlreadyOn) };
        // `acs_enable_plan` names the ACS Control register: two bytes inside
        // the extended space, at an even offset.
        let offset = u64::from(plan.control_offset);
        if !(0x100..PAGE_BYTES - 1).contains(&offset) || offset % 2 != 0 {
            return Err("root_port_unreadable");
        }
        // SAFETY: the page is this root port's, mapped writable, UC and NX
        // for this closure only; the offset is in bounds and aligned.
        unsafe { write_volatile((ECAM_VIRTUAL_ADDRESS + offset) as *mut u16, value) };
        let back = page.read_u32(plan.control_offset - 2);
        if back == u32::MAX || (back >> 16) as u16 != value || back as u16 != plan.now.capability {
            return Err("root_port_acs_did_not_stick");
        }
        Ok(AcsEnabled::Written)
    })
}

fn mapped<R>(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: &McfgSummary,
    (segment, bus, device, function): (u16, u8, u8, u8),
    writable: bool,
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

    // Supervisor-only, NX and uncached (PCD|PWT -> PAT entry 3); writable
    // only for `enable_root_port_acs`.
    let mut flags = PageTableFlags::PRESENT
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    if writable {
        flags |= PageTableFlags::WRITABLE;
    }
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
