//! Read-only identity probe of a FIFO (TIS) TPM's locality 0 (ADR-0147).
//!
//! The locality 0 register page, at the base the TPM2 table declares (or
//! the fixed TCG PC Client address when it declares none), is mapped at a
//! dedicated slot as supervisor-only, read-only, non-executable and
//! uncached, its identity registers are read, and the page is unmapped and
//! checked gone before the call returns. The identity probe's mapping
//! has no WRITABLE bit and writes nothing. Only the feature-gated command
//! transport (ADR-0148) maps the page writable, for `crate::tpm_tis`. Offsets are from QEMU 8.2.2 `include/hw/acpi/tpm.h` and
//! Linux v6.12 `drivers/char/tpm/tpm_tis_core.h` (saved under
//! `refs/tpm/`).

use core::ptr::read_volatile;
use limine::memmap::Entry;
use x86_64::structures::paging::{
    Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::iommu_detect::{TableAllocator, aperture_is_not_ram, pat_uc_mapping_supported};

/// Dedicated slot; distinct from the ECAM, detection, smoke and LAPIC slots.
pub const TPM_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0030_0000;
const PAGE_BYTES: u64 = 4096;

#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
const REG_ACCESS: u64 = 0x00;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
const REG_INTF_CAPABILITY: u64 = 0x14;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
const REG_STS: u64 = 0x18;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
const REG_INTERFACE_ID: u64 = 0x30;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
const REG_DID_VID: u64 = 0xf00;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
const REG_RID: u64 = 0xf04;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeError {
    InterruptsEnabled,
    PatNotUncached,
    Misaligned,
    #[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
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
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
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
/// The caller must hold no mapper over the live page tables while it calls
/// this (the rules of `crate::paging::live_mapper`); not compiler-checked.
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
pub fn probe_locality0(hhdm: u64, entries: &[&Entry], base: u64) -> Result<TisIdentity, ProbeError> {
    with_locality0(hhdm, entries, base, false, |page| {
        let at = |offset: u64| page + offset;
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
    })
}

/// Locality 0 registers through the dedicated slot (ADR-0148). Only
/// built by [`with_locality0_writable`], so it exists only while the
/// page is mapped writable and uncached.
#[cfg(any(wolfos_desktop, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub struct MappedLocality0 {
    page: u64,
}

#[cfg(any(wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
impl crate::tpm_tis::TisBus for MappedLocality0 {
    fn read8(&mut self, offset: u16) -> u8 {
        // SAFETY: offset is one of the TIS registers inside the mapped page.
        unsafe { read_volatile((self.page + u64::from(offset)) as *const u8) }
    }

    fn read32(&mut self, offset: u16) -> u32 {
        debug_assert_eq!(offset % 4, 0);
        // SAFETY: as above, and the offset is 4-byte aligned.
        unsafe { read_volatile((self.page + u64::from(offset)) as *const u32) }
    }

    fn write8(&mut self, offset: u16, value: u8) {
        // SAFETY: as above; the page is uncached device memory.
        unsafe { core::ptr::write_volatile((self.page + u64::from(offset)) as *mut u8, value) }
    }
}

/// The CRB registers and buffers of the same locality-0 page (ADR-0163).
/// Only the CRB transport in `crate::tpm_crb` uses it, and its layout
/// check keeps every buffer access inside this one mapped page.
#[cfg(any(wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
impl crate::tpm_crb::CrbBus for MappedLocality0 {
    fn read32(&mut self, offset: u16) -> u32 {
        assert!(offset % 4 == 0 && u64::from(offset) + 4 <= PAGE_BYTES);
        // SAFETY: the page is mapped uncached to locality 0 and the
        // offset is an aligned register inside it.
        unsafe { read_volatile((self.page + u64::from(offset)) as *const u32) }
    }

    fn write32(&mut self, offset: u16, value: u32) {
        assert!(offset % 4 == 0 && u64::from(offset) + 4 <= PAGE_BYTES);
        // SAFETY: as above; the page is uncached device memory.
        unsafe { core::ptr::write_volatile((self.page + u64::from(offset)) as *mut u32, value) }
    }

    fn read8(&mut self, offset: u16) -> u8 {
        assert!(u64::from(offset) < PAGE_BYTES);
        // SAFETY: a byte of the checked command/response buffer in the page.
        unsafe { read_volatile((self.page + u64::from(offset)) as *const u8) }
    }

    fn write8(&mut self, offset: u16, value: u8) {
        assert!(u64::from(offset) < PAGE_BYTES);
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile((self.page + u64::from(offset)) as *mut u8, value) }
    }
}

/// Map locality 0 writable (still supervisor-only, NX and uncached), run
/// `exchange` against it, and unmap. Only the TIS transport in
/// `crate::tpm_tis` touches the registers, and only ACCESS, STS and
/// DATA_FIFO are ever written.
/// The caller must hold no mapper over the live page tables while it calls
/// this (the rules of `crate::paging::live_mapper`); not compiler-checked.
/// `exchange` runs while this function's mapper is live, so it must not
/// build another.
#[cfg(any(feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub fn with_locality0_writable<R>(
    hhdm: u64,
    entries: &[&Entry],
    base: u64,
    exchange: impl FnOnce(&mut MappedLocality0) -> R,
) -> Result<R, ProbeError> {
    with_locality0(hhdm, entries, base, true, |page| exchange(&mut MappedLocality0 { page }))
}

/// Whether locality 0 at `base` can be mapped: nothing else is there.
#[cfg(wolfos_desktop)]
pub fn is_apart_from_memory(base: u64, entries: &[&Entry]) -> bool {
    base != 0 && base.is_multiple_of(PAGE_BYTES) && aperture_is_not_ram(base, PAGE_BYTES, entries)
}

/// [`with_locality0_writable`] for a `base` that [`is_apart_from_memory`] at
/// the start, when the memory map was there (ADR-0525).
#[cfg(wolfos_desktop)]
pub fn with_known_locality0<R>(hhdm: u64, base: u64, exchange: impl FnOnce(&mut MappedLocality0) -> R) -> Result<R, ProbeError> {
    with_mapped(hhdm, base, true, |page| exchange(&mut MappedLocality0 { page }))
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
fn with_locality0<R>(
    hhdm: u64,
    entries: &[&Entry],
    base: u64,
    writable: bool,
    access: impl FnOnce(u64) -> R,
) -> Result<R, ProbeError> {
    if !aperture_is_not_ram(base, PAGE_BYTES, entries) {
        return Err(ProbeError::OverlapsRam);
    }
    with_mapped(hhdm, base, writable, access)
}

fn with_mapped<R>(hhdm: u64, base: u64, writable: bool, access: impl FnOnce(u64) -> R) -> Result<R, ProbeError> {
    if x86_64::instructions::interrupts::are_enabled() {
        return Err(ProbeError::InterruptsEnabled);
    }
    if !pat_uc_mapping_supported() {
        return Err(ProbeError::PatNotUncached);
    }
    if base == 0 || base % PAGE_BYTES != 0 {
        return Err(ProbeError::Misaligned);
    }
    // SAFETY: interrupts are disabled (checked above) and only the BSP
    // changes the page tables; `access` only touches the TPM page; holding
    // no other mapper is the documented caller obligation.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return Err(ProbeError::InvalidCr3);
    };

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

    // Supervisor-only, NX and uncached (PCD|PWT -> PAT entry 3); read-only
    // unless the caller asked for the command transport.
    let mut flags = PageTableFlags::PRESENT
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    if writable {
        flags |= PageTableFlags::WRITABLE;
    }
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
    let result = translated.then(|| access(TPM_VIRTUAL_ADDRESS));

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
    result.ok_or(ProbeError::MappingFailed)
}
