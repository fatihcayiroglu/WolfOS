//! The BSP's xAPIC register page, mapped for the duration of one QEMU-only
//! interrupt-delivery proof at the shared xAPIC test slot.
//!
//! Callers map it with `ioapic_probe::map_device_page`, run with the APs
//! parked, and unmap it before returning; the I/O APIC keyboard flavor keeps
//! it mapped because its demo never returns. Only one proof uses the slot at a
//! time; each flavor compiles exactly one of them.

#[cfg(not(xhci_translated))]
use limine::memmap::Entry;
#[cfg(not(xhci_translated))]
use x86_64::structures::paging::OffsetPageTable;

#[cfg(not(xhci_translated))]
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::lapic_mmio;
#[cfg(not(xhci_translated))]
use crate::lapic_probe;

pub const SLOT: u64 = lapic_mmio::XAPIC_TEST_VIRTUAL_ADDRESS;
#[cfg(not(xhci_translated))]
pub const ID_OFFSET: usize = 0x20;
pub const TPR_OFFSET: usize = 0x80;
pub const ISR_BASE: usize = 0x100;
pub const IRR_BASE: usize = 0x200;

// The translated xHCI proof polls and never maps the page (ADR-0427).
#[cfg(not(xhci_translated))]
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

#[cfg(any(
    test,
    feature = "edu-msi-smoke",
    feature = "ioapic-irq-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "vtd-ir-smoke",
    all(feature = "xhci-smoke", not(xhci_translated)),
))]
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
