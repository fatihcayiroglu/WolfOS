//! QEMU-only live QXL ROM read: transient UC RO mapping of the sized
//! ROM BAR, volatile copy into a static buffer, then the pure
//! `qxl_rom_contract` parse. Follows the `virtio_gpu_common_mmio`
//! pattern: refuse RAM/framebuffer overlap, map only on the BSP with
//! interrupts disabled, always unmap (with flush) before returning,
//! and never dereference the BAR through the HHDM. No mode is set and
//! no QXL register is written in this stage.

use core::cell::UnsafeCell;

use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_FRAMEBUFFER, MEMMAP_USABLE,
};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
    Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::{pci, pmm, qxl_rom_contract, serial};

/// Dedicated slot pair (0xd000/0xe000), distinct from every other
/// virtio/IOMMU/LAPIC test slot including display-info's 0xb000/0xc000.
const TEST_SLOT: u64 = 0x0000_4000_0000_d000;
const PAGE_BYTES: u64 = 4096;
const MAX_ROM_BYTES: usize = 8192;

/// Single-CPU boot-path copy target (gate runs before AP startup);
/// the ROM window is unmapped before anything parses this buffer.
struct RomCopy(UnsafeCell<[u8; MAX_ROM_BYTES]>);
// SAFETY: only the BSP boot path touches this buffer, before AP startup.
unsafe impl Sync for RomCopy {}
static ROM_COPY: RomCopy = RomCopy(UnsafeCell::new([0; MAX_ROM_BYTES]));

struct TableAllocator;
// SAFETY: PMM returns unique aligned usable-RAM frames. Newly allocated
// page-table frames remain permanently owned by the active page tables.
unsafe impl FrameAllocator<Size4KiB> for TableAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        let physical = pmm::allocate_frame()?;
        Some(PhysFrame::containing_address(PhysAddr::new(physical)))
    }
}

fn disjoint_from_ram_and_framebuffer(base: u64, bytes: u64, entries: &[&Entry]) -> bool {
    let Some(end) = base.checked_add(bytes) else { return false };
    for entry in entries.iter().copied() {
        if !matches!(
            entry.type_,
            MEMMAP_USABLE
                | MEMMAP_BOOTLOADER_RECLAIMABLE
                | MEMMAP_EXECUTABLE_AND_MODULES
                | MEMMAP_ACPI_RECLAIMABLE
                | MEMMAP_ACPI_NVS
                | MEMMAP_FRAMEBUFFER
        ) {
            continue;
        }
        let Some(entry_end) = entry.base.checked_add(entry.length) else {
            return false;
        };
        if base < entry_end && entry.base < end {
            return false;
        }
    }
    true
}

pub fn verify(hhdm: u64, entries: &[&Entry], window: pci::QemuQxlRomWindow) -> bool {
    let aperture = window.aperture_bytes;
    if aperture != 4096 && aperture != 8192 {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL aperture");
        return false;
    }
    let pages = (aperture / PAGE_BYTES) as usize;
    if !disjoint_from_ram_and_framebuffer(window.physical_base, aperture, entries) {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL overlaps_memory");
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL interrupts_enabled");
        return false;
    }
    let (cr3_frame, _) = Cr3::read();
    let Some(pml4_va) = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL bad_cr3");
        return false;
    };
    let Some(hhdm_va) = VirtAddr::try_new(hhdm).ok() else {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL bad_hhdm");
        return false;
    };
    // SAFETY: only the BSP mutates these active tables; no AP was
    // started and interrupts are disabled. The PML4 itself is RAM in HHDM.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    let mut mapper = unsafe { OffsetPageTable::new(pml4, hhdm_va) };

    let mut mapped_pages: [Option<Page<Size4KiB>>; 2] = [None, None];
    let mut map_failed = false;
    for index in 0..pages {
        let target = VirtAddr::new(TEST_SLOT + index as u64 * PAGE_BYTES);
        if mapper.translate_addr(target).is_some() {
            map_failed = true;
            break;
        }
        let page = Page::<Size4KiB>::containing_address(target);
        let physical = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(
            window.physical_base + index as u64 * PAGE_BYTES,
        ));
        let flags = PageTableFlags::PRESENT | PageTableFlags::NO_CACHE | PageTableFlags::WRITE_THROUGH;
        // SAFETY: previously unmapped canonical pages, validated
        // non-RAM ROM BAR pages; no WRITABLE or USER_ACCESSIBLE flag.
        match unsafe { mapper.map_to(page, physical, flags, &mut TableAllocator) } {
            Ok(flush) => {
                flush.flush();
                mapped_pages[index] = Some(page);
            }
            Err(_) => {
                map_failed = true;
                break;
            }
        }
    }
    if map_failed {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL map");
        rollback(&mut mapper, &mut mapped_pages);
        return false;
    }

    let translated = (0..pages).all(|index| {
        let target = VirtAddr::new(TEST_SLOT + index as u64 * PAGE_BYTES);
        mapper.translate_addr(target).map(|frame| frame.as_u64())
            == Some(window.physical_base + index as u64 * PAGE_BYTES)
    });

    let buffer = ROM_COPY.0.get();
    if translated {
        // SAFETY: mapped ROM pages verified above; volatile reads only;
        // buffer is kernel BSS touched only here on the BSP boot path.
        unsafe {
            let out = &mut *buffer;
            for index in 0..aperture as usize {
                out[index] = ((TEST_SLOT + index as u64) as *const u8).read_volatile();
            }
        }
    }

    let restored = rollback(&mut mapper, &mut mapped_pages);
    if !translated || !restored {
        serial::write_line("WOLFOS_QXL_ROM_MODES_FAIL mapping_not_restored");
        return false;
    }

    let rom_bytes: &[u8] =
        unsafe { core::slice::from_raw_parts((*buffer).as_ptr(), aperture as usize) };
    let info = match qxl_rom_contract::parse_rom_modes(rom_bytes) {
        Ok(info) => info,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QXL_ROM_MODES_FAIL reason={}\n",
                error.label(),
            ));
            return false;
        }
    };
    // Bounding box over all modes (width-max and height-max may come
    // from different modes; this is a span diagnostic, not a mode).
    let mut max_width = 0u32;
    let mut max_height = 0u32;
    for mode in info.modes() {
        max_width = max_width.max(mode.width);
        max_height = max_height.max(mode.height);
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QXL_ROM_MODES_OK channel={} modes={} current_index={} bbox={}x{} ro=1 uc=1 pages={} writes=0 dma=0\n",
        info.channel_id,
        info.len(),
        info.current_mode_index,
        max_width,
        max_height,
        pages,
    ));
    true
}

fn rollback(
    mapper: &mut OffsetPageTable<'_>,
    mapped_pages: &mut [Option<Page<Size4KiB>>; 2],
) -> bool {
    let mut restored = true;
    for (index, slot) in mapped_pages.iter_mut().enumerate().rev() {
        if let Some(page) = slot.take() {
            match mapper.unmap(page) {
                Ok((_, flush)) => flush.flush(),
                Err(_) => restored = false,
            }
            // Sibling transient-mapping proofs re-translate after
            // unmap: a leaf that survives is not restored, whatever
            // unmap reported.
            let target = VirtAddr::new(TEST_SLOT + index as u64 * PAGE_BYTES);
            if mapper.translate_addr(target).is_some() {
                restored = false;
            }
        }
    }
    restored
}
