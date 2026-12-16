//! The BSP's xAPIC register page, mapped for the duration of one QEMU-only
//! interrupt-delivery proof at the shared xAPIC test slot.
//!
//! Callers map it with `ioapic_probe::map_device_page`, run with the APs
//! parked, and unmap it before returning; the I/O APIC keyboard flavor keeps
//! it mapped because its demo never returns. Only one proof uses the slot at a
//! time; each flavor compiles exactly one of them.

use limine::memmap::Entry;
use x86_64::VirtAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{OffsetPageTable, PageTable};

use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::{lapic_mmio, lapic_probe};

pub const SLOT: u64 = lapic_mmio::XAPIC_TEST_VIRTUAL_ADDRESS;
pub const ID_OFFSET: usize = 0x20;
pub const TPR_OFFSET: usize = 0x80;
pub const ISR_BASE: usize = 0x100;
pub const IRR_BASE: usize = 0x200;

/// The live page tables, for the BSP while it is the only page-table writer.
#[cfg_attr(any(feature = "xhci-smoke", feature = "virtio-net-msix-smoke"), allow(dead_code))]
pub fn mapper(hhdm: u64) -> Option<OffsetPageTable<'static>> {
    let (cr3_frame, _) = Cr3::read();
    let pml4_va = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())?;
    let hhdm_va = VirtAddr::try_new(hhdm).ok()?;
    // SAFETY: CR3 is the live root reachable through the HHDM; callers run
    // on the BSP with the APs parked with IF=0, so nothing else edits it.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    Some(unsafe { OffsetPageTable::new(pml4, hhdm_va) })
}

/// Map the BSP's xAPIC page UC at `SLOT`; returns its physical base.
pub fn map(
    mapper: &mut OffsetPageTable<'_>,
    hhdm: u64,
    entries: &[&Entry],
    bsp_lapic_id: u32,
) -> Result<u64, &'static str> {
    let base = lapic_probe::bsp_mmio_base(bsp_lapic_id).ok_or("no_xapic")?;
    map_device_page(mapper, hhdm, entries, SLOT, base)?;
    if read(ID_OFFSET) >> 24 != bsp_lapic_id {
        if !unmap_device_page(mapper, SLOT, base) {
            return Err("lapic_unmap_failed");
        }
        return Err("lapic_identity_mismatch");
    }
    Ok(base)
}

#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
pub fn unmap(mapper: &mut OffsetPageTable<'_>, base: u64) -> bool {
    unmap_device_page(mapper, SLOT, base)
}

pub fn read(offset: usize) -> u32 {
    // SAFETY: only called while the page is mapped UC at SLOT (between
    // `map` and `unmap`, including from the proofs' interrupt handlers);
    // offsets are 16-byte aligned xAPIC registers.
    unsafe { ((SLOT as usize + offset) as *const u32).read_volatile() }
}

pub fn write(offset: usize, value: u32) {
    // SAFETY: as for `read`.
    unsafe { ((SLOT as usize + offset) as *mut u32).write_volatile(value) }
}

/// True when the task priority would hold back `vector`'s priority class.
pub fn tpr_blocks(vector: u8) -> bool {
    read(TPR_OFFSET) & 0xf0 >= u32::from(vector & 0xf0)
}

/// The vector's bit in the ISR or IRR bank (eight registers, 16-byte stride).
pub fn vector_bit(base: usize, vector: u8) -> bool {
    read(base + 0x10 * usize::from(vector / 32)) & (1 << (vector % 32)) != 0
}

/// Neither in service nor requested: every delivery was acknowledged.
pub fn vector_idle(vector: u8) -> bool {
    !vector_bit(ISR_BASE, vector) && !vector_bit(IRR_BASE, vector)
}
