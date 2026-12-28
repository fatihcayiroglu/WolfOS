//! WolfOS P1: safely exercise x86-64 4-KiB page mapping.
//!
//! This is NOT a new address space or general VMM yet. We modify the active
//! Limine page tables at one deliberately unused lower-half kernel-test slot.
//! The bootloader's HHDM remains required to access page tables and RAM.
//! One boot CPU only, with maskable interrupts disabled.

#[cfg(feature = "paging-fault-smoke")]
use core::arch::asm;

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{OffsetPageTable, PageTable};
use x86_64::VirtAddr;
#[cfg(feature = "smoke-exit")]
use x86_64::structures::paging::{
    FrameAllocator, Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate,
};
#[cfg(feature = "smoke-exit")]
use x86_64::PhysAddr;
#[cfg(feature = "smoke-exit")]
use crate::{pmm, serial};

/// Canonical lower-half virtual address deliberately outside Limine mappings.
/// Do not expose this slot to userspace or general kernel applications.
#[cfg(feature = "smoke-exit")]
pub const TEST_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0000_0000;
#[cfg(feature = "smoke-exit")]
const MAGIC: u64 = 0x574f_4c46_4f53_5031; // "WOLFOSP1"

#[cfg(feature = "smoke-exit")]
struct TableFrameAllocator {
    allocated: usize,
}

// SAFETY: only allocates distinct 4-KiB-aligned MEMMAP_USABLE physical frames
// from WolfOS PMM, which permanently owns allocated frames until freed.
#[cfg(feature = "smoke-exit")]
unsafe impl FrameAllocator<Size4KiB> for TableFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        let physical = pmm::allocate_frame()?;
        self.allocated += 1;
        Some(PhysFrame::containing_address(PhysAddr::new(physical)))
    }
}

fn hhdm_virtual(hhdm_offset: u64, physical: u64) -> Option<VirtAddr> {
    let address = hhdm_offset.checked_add(physical)?;
    VirtAddr::try_new(address).ok()
}

/// Why [`live_mapper_checked`] built no mapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveMapperError {
    /// `hhdm` plus the PML4 address in CR3 overflows or is not canonical.
    Root,
    /// `hhdm` itself is not a canonical address.
    Offset,
}

/// The live kernel page tables: the PML4 that CR3 names, reached through
/// Limine's HHDM at `hhdm`. None if either address is not canonical. This is
/// the shared builder for a mapper over the live tables (ADR-0225).
///
/// # Safety
/// While the returned mapper lives:
/// - no other reference to the PML4 or any page-table page below it may be
///   live: not a second mapper from here, not one built inline, not a raw
///   `&mut PageTable`;
/// - this CPU is the only one that changes the tables, and neither its own
///   interrupt or exception handlers nor another CPU change them;
/// - no other CPU uses an entry while this CPU changes it, or after this
///   CPU removes it without a TLB shootdown;
/// - CR3 does not change.
///
/// `hhdm` must be Limine's HHDM offset, which maps the PML4 and every
/// page-table page below it for the life of the kernel; that is why the
/// lifetime is `'static`, and the rules above are what keep the borrow
/// unique.
static LIVE_MAPS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// How many live mappers were made so far: the kernel's mappings may have
/// changed whenever this did.
#[cfg(wolfos_desktop)]
pub(crate) fn live_maps() -> u64 {
    LIVE_MAPS.load(core::sync::atomic::Ordering::Acquire)
}

pub(crate) unsafe fn live_mapper(hhdm: u64) -> Option<OffsetPageTable<'static>> {
    // SAFETY: the caller upholds the contract above, which is the same one.
    unsafe { live_mapper_checked(hhdm) }.ok()
}

/// Whether PAT entry 5 is write-combining, as Limine leaves it.
#[cfg(wolfos_desktop)]
fn write_combining() -> bool {
    // SAFETY: IA32_PAT exists on every x86-64 CPU; reading it changes nothing.
    let pat = unsafe { x86_64::registers::model_specific::Msr::new(0x277).read() };
    pat >> 40 & 0xff == 1
}

/// Have the stores to a 2 MiB page of device memory gathered on their way
/// (write-combining), if the CPU is set up for it. Whether it is so.
///
/// # Safety
/// `mapper` is the live one, and the page is mapped to a device's pixels:
/// order and number of the stores must not matter to it.
#[cfg(wolfos_desktop)]
pub(crate) unsafe fn gather_stores(mapper: &mut OffsetPageTable<'_>, at: VirtAddr) -> bool {
    use x86_64::structures::paging::PageTableFlags;
    /// In an entry for a 2 MiB page: the PAT bit lies among the address's.
    const PAT_LARGE: u64 = 1 << 12;
    if !write_combining() {
        return false;
    }
    let offset = mapper.phys_offset();
    let mut table: *mut PageTable = mapper.level_4_table_mut();
    for index in [at.p4_index(), at.p3_index()] {
        // SAFETY: a live table, reached through the direct map; only the
        // boot CPU changes any.
        let entry = unsafe { &(&*table)[index] };
        if !entry.flags().contains(PageTableFlags::PRESENT) || entry.flags().contains(PageTableFlags::HUGE_PAGE) {
            return false;
        }
        table = (offset + entry.addr().as_u64()).as_mut_ptr();
    }
    // SAFETY: as above.
    let entry = unsafe { &mut (&mut *table)[at.p2_index()] };
    if !entry.flags().contains(PageTableFlags::PRESENT | PageTableFlags::HUGE_PAGE) {
        return false;
    }
    // Entry 5 is PAT and PWT without PCD.
    let flags = (entry.flags() | PageTableFlags::WRITE_THROUGH) - PageTableFlags::NO_CACHE;
    entry.set_addr(x86_64::PhysAddr::new(entry.addr().as_u64() | PAT_LARGE), flags);
    x86_64::instructions::tlb::flush(at);
    true
}

/// [`live_mapper`], for callers that report a bad root address and a bad
/// HHDM offset separately (ADR-0228). The root is checked first.
///
/// # Safety
/// The same contract as [`live_mapper`].
pub(crate) unsafe fn live_mapper_checked(
    hhdm: u64,
) -> Result<OffsetPageTable<'static>, LiveMapperError> {
    // A live mapper may change the kernel's own mappings: programs' kept
    // translations (PCID, ADR-0368) are dropped before their next slice.
    LIVE_MAPS.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
    let (root, _) = Cr3::read();
    let root_virtual = hhdm_virtual(hhdm, root.start_address().as_u64())
        .ok_or(LiveMapperError::Root)?;
    let offset = VirtAddr::try_new(hhdm).map_err(|_| LiveMapperError::Offset)?;
    // SAFETY: the HHDM maps the live PML4 and the tables below it, and the
    // caller guarantees no one else reads or writes them meanwhile.
    let pml4 = unsafe { &mut *root_virtual.as_mut_ptr::<PageTable>() };
    // SAFETY: as above; every physical frame is at `hhdm + physical`.
    Ok(unsafe { OffsetPageTable::new(pml4, offset) })
}

#[cfg(feature = "smoke-exit")]
pub fn mapping_roundtrip(hhdm_offset: u64) -> bool {
    // SAFETY: early, single-core serialized initialization with external
    // IRQs masked; the mapper is dropped before boot continues.
    let Some(mut mapper) = (unsafe { live_mapper(hhdm_offset) }) else {
        serial::write_line("WOLFOS_PAGING_ERROR invalid HHDM pointer");
        return false;
    };

    let target = VirtAddr::new(TEST_VIRTUAL_ADDRESS);
    let page = Page::<Size4KiB>::containing_address(target);
    if mapper.translate_addr(target).is_some() {
        serial::write_line("WOLFOS_PAGING_ERROR test address already mapped");
        return false;
    }

    let before = pmm::statistics();
    let Some(data_phys) = pmm::allocate_frame() else {
        serial::write_line("WOLFOS_PAGING_ERROR no free frame");
        return false;
    };
    let data_frame = PhysFrame::containing_address(PhysAddr::new(data_phys));
    let mut tables = TableFrameAllocator { allocated: 0 };
    let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE;

    // SAFETY: page was verified unmapped. The data frame belongs to PMM and
    // is not used in another virtual mapping managed by WolfOS. We allocate
    // fresh page-table frames as needed; they remain owned by active CR3.
    let mapped = unsafe { mapper.map_to(page, data_frame, flags, &mut tables) };
    let Ok(flush) = mapped else {
        serial::write_line("WOLFOS_PAGING_ERROR map_to failed");
        return false; // fatal to test: boot caller halts; no reuse of frames
    };
    flush.flush();

    if mapper.translate_addr(target).map(|p| p.as_u64()) != Some(data_phys) {
        serial::write_line("WOLFOS_PAGING_ERROR translation mismatch");
        return false;
    }

    // SAFETY: mapping is present and writable; exactly one u64 fits in page.
    unsafe {
        let pointer = target.as_mut_ptr::<u64>();
        pointer.write_volatile(MAGIC);
        if pointer.read_volatile() != MAGIC {
            serial::write_line("WOLFOS_PAGING_ERROR read/write mismatch");
            return false;
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PAGING_MAP_OK va={:#x} phys={:#x} table_frames={}\n",
        TEST_VIRTUAL_ADDRESS, data_phys, tables.allocated
    ));

    let Ok((unmapped, flush)) = mapper.unmap(page) else {
        serial::write_line("WOLFOS_PAGING_ERROR unmap failed");
        return false;
    };
    flush.flush(); // invalidates TLB entry for the virtual page

    if unmapped.start_address().as_u64() != data_phys
        || mapper.translate_addr(target).is_some()
    {
        serial::write_line("WOLFOS_PAGING_ERROR stale mapping after unmap");
        return false;
    }

    // Safe to return only the data frame: intermediate page-table frames
    // remain in the active address space. Reclamation comes in a later PR.
    if pmm::free_frame(data_phys).is_err() {
        serial::write_line("WOLFOS_PAGING_ERROR frame release failed");
        return false;
    }
    let after = pmm::statistics();
    if after.allocated_frames != before.allocated_frames + tables.allocated {
        serial::write_line("WOLFOS_PAGING_ERROR frame ownership mismatch");
        return false;
    }
    serial::write_line("WOLFOS_PAGING_UNMAP_OK");
    true
}

#[cfg(feature = "paging-fault-smoke")]
pub fn trigger_unmapped_read() -> ! {
    serial::write_line("WOLFOS_PAGING_FAULT_TEST_BEGIN");
    // SAFETY: privileged QEMU-only negative test. Use assembly instead of an
    // invalid Rust pointer read (which could cause undefined behavior).
    // Target was unmapped and TLB flushed by mapping_roundtrip().
    unsafe {
        asm!(
            "mov rax, qword ptr [rax]",
            inout("rax") TEST_VIRTUAL_ADDRESS => _,
            options(nostack, readonly, preserves_flags)
        );
    }
    serial::write_line("WOLFOS_PAGING_FAULT_TEST_FAILED no fault");
    crate::halt_forever()
}
