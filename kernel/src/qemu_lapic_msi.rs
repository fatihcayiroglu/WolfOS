//! QEMU-only xAPIC harness shared by the VT-d (ADR-0124) and AMD-Vi
//! (ADR-0178) EDU MSI smokes: the MSI and spurious vectors and their
//! handlers, the delivery counters, the legacy PIC masks and a
//! temporary UC mapping of the BSP xAPIC page at a caller-chosen
//! vacant slot. Compiled only with a QEMU IOMMU smoke feature. It
//! touches only LAPIC registers the smokes save and restore (SVR) or
//! read (TPR, ISR, IRR) and writes EOI from the MSI handler.

use core::arch::asm;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use x86_64::structures::idt::InterruptStackFrame;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTableFlags, PhysFrame, Size4KiB,
    Translate,
};
use x86_64::{PhysAddr, VirtAddr};

/// Vector the EDU MSI is delivered on. Installed in the IDT only in
/// the QEMU IOMMU smoke flavors.
pub const IR_MSI_VECTOR: u8 = 0x61;
/// xAPIC spurious vector used while a smoke software-enables the
/// local APIC; spurious interrupts take no EOI.
pub const IR_SPURIOUS_VECTOR: u8 = 0xff;
pub(crate) const LAPIC_TPR: usize = 0x80;
pub(crate) const LAPIC_EOI: usize = 0xb0;
pub(crate) const LAPIC_SVR: usize = 0xf0;
pub(crate) const LAPIC_ISR: usize = 0x100;
pub(crate) const LAPIC_IRR: usize = 0x200;
pub(crate) const LAPIC_SVR_ENABLE: u32 = 1 << 8;
pub(crate) const PIC_MASTER_DATA: u16 = 0x21;
pub(crate) const PIC_SLAVE_DATA: u16 = 0xa1;

pub(crate) static IR_MSI_COUNT: AtomicU32 = AtomicU32::new(0);
pub(crate) static IR_SPURIOUS_COUNT: AtomicU32 = AtomicU32::new(0);
/// Virtual address of the mapped EOI register, or 0 when no smoke
/// mapping is live.
pub(crate) static IR_LAPIC_EOI: AtomicU64 = AtomicU64::new(0);

/// EDU MSI handler: count it and EOI through the smoke's own LAPIC
/// mapping (published only while that mapping is live).
pub extern "x86-interrupt" fn ir_msi_irq(_frame: InterruptStackFrame) {
    IR_MSI_COUNT.fetch_add(1, Ordering::SeqCst);
    let eoi = IR_LAPIC_EOI.load(Ordering::SeqCst);
    if eoi != 0 {
        // SAFETY: nonzero only while a smoke slot maps the BSP xAPIC
        // page UC and writable; EOI is a 32-bit aligned register.
        unsafe { (eoi as *mut u32).write_volatile(0) };
    }
}

/// An xAPIC spurious interrupt has no in-service bit: no EOI.
pub extern "x86-interrupt" fn ir_spurious(_frame: InterruptStackFrame) {
    IR_SPURIOUS_COUNT.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn port_out(port: u16, value: u8) {
    // SAFETY: legacy PIC data ports, BSP-only QEMU smoke, ring 0.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) };
}

pub(crate) fn port_in(port: u16) -> u8 {
    let value: u8;
    // SAFETY: as above.
    unsafe { asm!("in al, dx", in("dx") port, lateout("al") value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Read an xAPIC register through `slot`.
pub(crate) fn read(slot: u64, offset: usize) -> u32 {
    // SAFETY: callers only pass a slot that `map` mapped to the xAPIC
    // page and has not unmapped.
    unsafe { ((slot as usize + offset) as *const u32).read_volatile() }
}

pub(crate) fn write(slot: u64, offset: usize, value: u32) {
    // SAFETY: as above; the page is mapped writable and UC.
    unsafe { ((slot as usize + offset) as *mut u32).write_volatile(value) };
}

// The AMD-Vi stage checks whole IRR/ISR banks instead.
#[cfg_attr(not(feature = "qemu-iommu-smoke"), allow(dead_code))]
pub(crate) fn vector_bit(slot: u64, bank: usize, vector: u8) -> bool {
    read(slot, bank + usize::from(vector / 32) * 0x10) & (1 << (vector % 32)) != 0
}

pub(crate) fn bank_empty(slot: u64, bank: usize) -> bool {
    (0..8).all(|index| read(slot, bank + index * 0x10) == 0)
}

/// Map the xAPIC page at `base` UC at the vacant `slot`. Refuses an
/// occupied slot; succeeds only if the slot then translates to `base`.
pub(crate) fn map(
    mapper: &mut OffsetPageTable<'_>,
    slot: u64,
    base: u64,
    allocator: &mut impl FrameAllocator<Size4KiB>,
) -> bool {
    let target = VirtAddr::new(slot);
    if mapper.translate_addr(target).is_some() {
        return false;
    }
    let page = Page::<Size4KiB>::containing_address(target);
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(base));
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    // SAFETY: one vacant supervisor slot mapped UC to the BSP xAPIC
    // page, which the caller checked is outside every RAM range.
    match unsafe { mapper.map_to(page, frame, flags, allocator) } {
        Ok(flush) => flush.flush(),
        Err(_) => return false,
    }
    mapper.translate_addr(target).map(|address| address.as_u64()) == Some(base)
}

/// Undo `map`: true only if the slot held `base` and is now vacant.
pub(crate) fn unmap(mapper: &mut OffsetPageTable<'_>, slot: u64, base: u64) -> bool {
    let page = Page::<Size4KiB>::containing_address(VirtAddr::new(slot));
    match mapper.unmap(page) {
        Ok((frame, flush)) => {
            flush.flush();
            frame.start_address().as_u64() == base
                && mapper.translate_addr(VirtAddr::new(slot)).is_none()
        }
        Err(_) => false,
    }
}
