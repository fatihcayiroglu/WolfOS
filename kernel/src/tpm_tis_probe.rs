//! Read-only identity probe of a FIFO (TIS) TPM's locality 0 (ADR-0147).
//!
//! The locality 0 register page, at the base the TPM2 table declares (or
//! the fixed TCG PC Client address when it declares none), is mapped at a
//! dedicated slot as supervisor-only, read-only, non-executable and
//! uncached, its identity registers are read, and the page is unmapped and
//! checked gone before the call returns. The mapping has no WRITABLE bit:
//! nothing here requests a locality, sends a command or writes any TPM
//! register. Offsets are from QEMU 8.2.2 `include/hw/acpi/tpm.h` and
//! Linux v6.12 `drivers/char/tpm/tpm_tis_core.h` (saved under
//! `refs/tpm/`).

use core::ptr::read_volatile;
use limine::memmap::Entry;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::iommu_detect::{TableAllocator, aperture_is_not_ram, pat_uc_mapping_supported};

/// Dedicated slot; distinct from the ECAM, detection, smoke and LAPIC slots.
pub const TPM_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0030_0000;
const PAGE_BYTES: u64 = 4096;

const REG_ACCESS: u64 = 0x00;
const REG_INTF_CAPABILITY: u64 = 0x14;
const REG_STS: u64 = 0x18;
const REG_INTERFACE_ID: u64 = 0x30;
const REG_DID_VID: u64 = 0xf00;
const REG_RID: u64 = 0xf04;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeError {
    InterruptsEnabled,
    PatNotUncached,
    Misaligned,
    OverlapsRam,
    HhdmAliasOutOfRange,
    CacheableAlias,
    SlotOccupied,
    InvalidCr3,
    MappingFailed,
    /// The slot could not be emptied again. The caller must stop.
    Rollback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TisIdentity {
    pub access: u8,
    pub sts: u32,
    pub intf_capability: u32,
    pub interface_id: u32,
    pub did_vid: u32,
    pub rid: u8,
}

/// Map locality 0 of the FIFO TPM at `base`, read its identity, unmap.
///
/// Boot processor only, with interrupts disabled: it is the sole
/// page-table writer and the slot is not shared.
pub fn probe_locality0(hhdm: u64, entries: &[&Entry], base: u64) -> Result<TisIdentity, ProbeError> {
    if x86_64::instructions::interrupts::are_enabled() {
        return Err(ProbeError::InterruptsEnabled);
    }
    if !pat_uc_mapping_supported() {
        return Err(ProbeError::PatNotUncached);
    }
    if base == 0 || base % PAGE_BYTES != 0 {
        return Err(ProbeError::Misaligned);
    }
    if !aperture_is_not_ram(base, PAGE_BYTES, entries) {
        return Err(ProbeError::OverlapsRam);
    }
    let (cr3_frame, _) = Cr3::read();
    let (Some(pml4_va), Ok(hhdm_va)) = (
        hhdm.checked_add(cr3_frame.start_address().as_u64())
            .and_then(|address| VirtAddr::try_new(address).ok()),
        VirtAddr::try_new(hhdm),
    ) else {
        return Err(ProbeError::InvalidCr3);
    };
    // SAFETY: CR3 is the live root, reachable through Limine's HHDM; only
    // the BSP runs and it is the sole page-table writer at this point.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    let mut mapper = unsafe { OffsetPageTable::new(pml4, hhdm_va) };

    let alias = hhdm
        .checked_add(base)
        .and_then(|address| VirtAddr::try_new(address).ok())
        .ok_or(ProbeError::HhdmAliasOutOfRange)?;
    if mapper.translate_addr(alias).is_some() {
        return Err(ProbeError::CacheableAlias);
    }
    let slot = VirtAddr::new(TPM_VIRTUAL_ADDRESS);
    if mapper.translate_addr(slot).is_some() {
        return Err(ProbeError::SlotOccupied);
    }

    // Read-only, supervisor-only, NX and uncached (PCD|PWT -> PAT entry 3).
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let page = Page::<Size4KiB>::containing_address(slot);
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(base));
    // SAFETY: the slot is vacant; the frame is the TPM's locality 0 page,
    // outside every RAM/firmware/framebuffer range, with no HHDM alias.
    let mapped = match unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) } {
        Ok(flush) => {
            flush.flush();
            true
        }
        Err(_) => false,
    };
    let translated =
        mapped && mapper.translate_addr(slot).map(|address| address.as_u64()) == Some(base);
    let identity = translated.then(|| {
        let at = |offset: u64| TPM_VIRTUAL_ADDRESS + offset;
        // SAFETY: the page is mapped read-only and uncached to locality 0;
        // every offset is inside it and naturally aligned for its width.
        unsafe {
            TisIdentity {
                access: read_volatile(at(REG_ACCESS) as *const u8),
                sts: read_volatile(at(REG_STS) as *const u32),
                intf_capability: read_volatile(at(REG_INTF_CAPABILITY) as *const u32),
                interface_id: read_volatile(at(REG_INTERFACE_ID) as *const u32),
                did_vid: read_volatile(at(REG_DID_VID) as *const u32),
                rid: read_volatile(at(REG_RID) as *const u8),
            }
        }
    });

    let mut restored = true;
    if mapped {
        match mapper.unmap(page) {
            Ok((frame, flush)) => {
                flush.flush();
                restored &= frame.start_address().as_u64() == base;
            }
            Err(_) => restored = false,
        }
    }
    restored &= mapper.translate_addr(slot).is_none();
    if !restored {
        return Err(ProbeError::Rollback);
    }
    identity.ok_or(ProbeError::MappingFailed)
}
