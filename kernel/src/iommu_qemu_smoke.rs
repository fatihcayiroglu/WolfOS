//! Isolated QEMU-only Intel VT-d hardware probe.
//!
//! This proves ACPI discovery, a transient UC mapping, and real emulated
//! capability-register reads and root/context programming. It does not enable
//! translation, PCI bus mastering, DMA, or a driver.

use core::arch::asm;
use core::ptr::NonNull;
use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_FRAMEBUFFER, MEMMAP_USABLE,
};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame,
    Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::iommu_backend::{
    IommuError, IommuMmioWindow, IommuTablePage, PciFunction, VtdCapabilities,
    VtdContextTable, VtdRootTable, VTD_REG_CAP, VTD_REG_CCMD, VTD_REG_ECAP,
    VTD_REG_GCMD, VTD_REG_GSTS, VTD_REG_RTADDR, VTD_REG_VERSION,
};
use crate::{pmm, serial};

const TEST_SLOT: u64 = 0x0000_4000_0000_6000;
const PAGE_BYTES: u64 = 4096;
const GCMD_TRANSLATION_ENABLE: u32 = 1 << 31;
const GCMD_SET_ROOT_TABLE: u32 = 1 << 30;
const GSTS_ROOT_TABLE_POINTER_STATUS: u32 = 1 << 30;
const CCMD_INVALIDATION_COMPLETION: u64 = 1 << 63;
const CCMD_GLOBAL_INVALIDATION: u64 = 1 << 61;
const MAX_REGISTER_POLLS: usize = 1_000_000;

struct TableAllocator;

// SAFETY: PMM returns unique aligned usable-RAM frames. These page-table
// frames remain owned by the active address space.
unsafe impl FrameAllocator<Size4KiB> for TableAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        Some(PhysFrame::containing_address(PhysAddr::new(
            pmm::allocate_frame()?,
        )))
    }
}

struct TestTablePage {
    physical: u64,
    virtual_page: NonNull<IommuTablePage>,
}

fn allocate_test_table_page(hhdm: u64) -> Result<TestTablePage, IommuError> {
    let physical = pmm::allocate_frame().ok_or(IommuError::InvalidPage)?;
    let address = hhdm
        .checked_add(physical)
        .and_then(|address| VirtAddr::try_new(address).ok())
        .ok_or(IommuError::InvalidPage)?;
    let virtual_page = NonNull::new(address.as_mut_ptr::<IommuTablePage>())
        .ok_or(IommuError::InvalidPage)?;
    // SAFETY: this is a unique PMM-owned 4-KiB frame mapped by the HHDM.
    unsafe { virtual_page.as_ptr().write(IommuTablePage::zeroed()) };
    Ok(TestTablePage {
        physical,
        virtual_page,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PollError {
    Register(IommuError),
    Timeout,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SetupError {
    Register(IommuError),
    Timeout,
}

impl From<IommuError> for SetupError {
    fn from(error: IommuError) -> Self {
        Self::Register(error)
    }
}

impl From<PollError> for SetupError {
    fn from(error: PollError) -> Self {
        match error {
            PollError::Register(register) => Self::Register(register),
            PollError::Timeout => Self::Timeout,
        }
    }
}

fn wait_register32(
    window: &mut IommuMmioWindow<'_>,
    offset: u64,
    mask: u32,
    set: bool,
    budget: usize,
) -> Result<(), PollError> {
    for _ in 0..budget {
        let value = window.read32(offset).map_err(PollError::Register)?;
        if (value & mask != 0) == set {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(PollError::Timeout)
}

fn wait_register64(
    window: &mut IommuMmioWindow<'_>,
    offset: u64,
    mask: u64,
    set: bool,
    budget: usize,
) -> Result<(), PollError> {
    for _ in 0..budget {
        let value = window.read64(offset).map_err(PollError::Register)?;
        if (value & mask != 0) == set {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(PollError::Timeout)
}

fn program_root_and_invalidate(
    hhdm: u64,
    width: u8,
    device: PciFunction,
    window: &mut IommuMmioWindow<'_>,
) -> bool {
    let initial_status = match window.read32(VTD_REG_GSTS) {
        Ok(status) => status,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL status_read={error:?}\n"
            ));
            return false;
        }
    };
    if initial_status & (GCMD_TRANSLATION_ENABLE | GSTS_ROOT_TABLE_POINTER_STATUS) != 0 {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL unexpected_active_unit");
        return false;
    }

    // Exercise the bounded timeout branch before any hardware writes. The
    // zero budget guarantees this synthetic timeout cannot delay the boot or
    // change the unit's disabled state.
    if wait_register32(
        window,
        VTD_REG_GSTS,
        GCMD_TRANSLATION_ENABLE,
        true,
        0,
    ) != Err(PollError::Timeout)
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL timeout_guard");
        return false;
    }

    let result = (|| -> Result<_, SetupError> {
        let root = allocate_test_table_page(hhdm)?;
        let context = allocate_test_table_page(hhdm)?;
        let second_level = allocate_test_table_page(hhdm)?;

        // All frames are unique PMM pages. Build a valid device context for
        // the first validated endpoint scope, but leave its second-level map
        // empty. Translation remains disabled throughout this smoke stage.
        let context_page = unsafe { &mut *context.virtual_page.as_ptr() };
        let mut context_table = VtdContextTable::new(
            context_page,
            context.physical,
            device.segment,
            width,
        )?;
        context_table.install_second_level(device, 1, second_level.physical)?;

        let root_page = unsafe { &mut *root.virtual_page.as_ptr() };
        let mut root_table =
            VtdRootTable::new(root_page, root.physical, device.segment, width)?;
        root_table.install_context_table(device.bus, &context_table)?;
        if !root_table.contains_context_table(device.bus, context.physical) {
            return Err(SetupError::Register(IommuError::CorruptTable));
        }
        drop(root_table);
        drop(context_table);

        window.write64(VTD_REG_RTADDR, root.physical)?;
        window.write32(VTD_REG_GCMD, GCMD_SET_ROOT_TABLE)?;
        wait_register32(
            window,
            VTD_REG_GSTS,
            GSTS_ROOT_TABLE_POINTER_STATUS,
            true,
            MAX_REGISTER_POLLS,
        )
        .map_err(SetupError::from)?;
        if window.read64(VTD_REG_RTADDR)? != root.physical {
            return Err(SetupError::Register(IommuError::ForeignTable));
        }

        window.write64(
            VTD_REG_CCMD,
            CCMD_INVALIDATION_COMPLETION | CCMD_GLOBAL_INVALIDATION,
        )?;
        wait_register64(
            window,
            VTD_REG_CCMD,
            CCMD_INVALIDATION_COMPLETION,
            false,
            MAX_REGISTER_POLLS,
        )
        .map_err(SetupError::from)?;

        let status = window.read32(VTD_REG_GSTS)?;
        if status & GCMD_TRANSLATION_ENABLE != 0 {
            return Err(SetupError::Register(IommuError::CorruptTable));
        }
        Ok((root.physical, context.physical, status))
    })();

    match result {
        Ok((root, context, status)) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_PROGRAM_OK root={:#x} context={:#x} device={:04x}:{:02x}:{:02x}.{} root_status=1 invalidation_complete=1 timeout_path=bounded_zero_budget te=0 bme=0\n",
                root,
                context,
                device.segment,
                device.bus,
                device.device,
                device.function,
            ));
            status & GCMD_TRANSLATION_ENABLE == 0
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL root_or_invalidation={error:?} te=0 bme=0\n"
            ));
            false
        }
    }
}

fn aperture_is_not_ram(base: u64, entries: &[&Entry]) -> bool {
    let Some(end) = base.checked_add(PAGE_BYTES) else {
        return false;
    };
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
        let Some(region_end) = entry.base.checked_add(entry.length) else {
            return false;
        };
        if base < region_end && entry.base < end {
            return false;
        }
    }
    true
}

fn pat_uc_mapping_supported() -> bool {
    let low: u32;
    let high: u32;
    // SAFETY: IA32_PAT is available on x86-64. The read-only MSR access runs
    // at CPL0; page flags select PAT entry 3 (PWT=1, PCD=1, PAT=0).
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") 0x277_u32,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags),
        );
    }
    let pat = (u64::from(high) << 32) | u64::from(low);
    matches!((pat >> 24) & 0xff, 0x00 | 0x07)
}

pub fn verify(
    hhdm: u64,
    entries: &[&Entry],
    register_base: u64,
    physical_address_width: u8,
    segment: u16,
    device: PciFunction,
) -> bool {
    if segment != 0 || !aperture_is_not_ram(register_base, entries) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL unsupported_segment_or_aperture");
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL interrupts_enabled");
        return false;
    }
    if !pat_uc_mapping_supported() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL pat_entry_not_uncached");
        return false;
    }

    let (cr3_frame, _) = Cr3::read();
    let Some(pml4_va) = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_cr3");
        return false;
    };
    let Some(hhdm_va) = VirtAddr::try_new(hhdm).ok() else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_hhdm");
        return false;
    };
    let Some(hhdm_register_va) = hhdm
        .checked_add(register_base)
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_register_address");
        return false;
    };

    // SAFETY: boot remains BSP-only with interrupts disabled. CR3 and the
    // HHDM provide the active page-table root and its RAM-only offset.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    let mut mapper = unsafe { OffsetPageTable::new(pml4, hhdm_va) };
    if mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
        || mapper.translate_addr(hhdm_register_va).is_some()
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL mapping_alias_or_slot_occupied");
        return false;
    }

    let page = Page::<Size4KiB>::containing_address(VirtAddr::new(TEST_SLOT));
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(register_base));
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    // SAFETY: one vacant test slot is mapped to a page-aligned IOMMU
    // aperture excluded from RAM, ACPI, boot modules, and framebuffer memory.
    let Ok(flush) = (unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) }) else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL map");
        return false;
    };
    flush.flush();

    let mapping_ok = mapper.translate_addr(VirtAddr::new(TEST_SLOT))
        .map(|address| address.as_u64()) == Some(register_base);
    let snapshot = if mapping_ok {
        // SAFETY: the live page is exactly one supervisor-only, NX, UC
        // register aperture with no HHDM alias. The wrapper bounds all reads.
        let base = unsafe { NonNull::new_unchecked(TEST_SLOT as *mut u8) };
        unsafe { IommuMmioWindow::from_mapped(base, register_base, PAGE_BYTES as usize) }
            .and_then(|mut window| {
                let version = window.read32(VTD_REG_VERSION)?;
                let cap = window.read64(VTD_REG_CAP)?;
                let ecap = window.read64(VTD_REG_ECAP)?;
                let capabilities = VtdCapabilities::from_snapshot(
                    register_base,
                    physical_address_width,
                    version,
                    cap,
                    ecap,
                );
                let capabilities = capabilities?;
                if !program_root_and_invalidate(
                    hhdm,
                    physical_address_width,
                    device,
                    &mut window,
                ) {
                    return Err(IommuError::InvalidMmioMapping);
                }
                Ok((version, cap, ecap, capabilities))
            })
            .ok()
    } else {
        None
    };

    let unmap_result = mapper.unmap(page);
    let (unmapped, flush) = match unmap_result {
        Ok(result) => result,
        Err(_) => {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL unmap");
            return false;
        }
    };
    flush.flush();
    if !mapping_ok
        || unmapped.start_address().as_u64() != register_base
        || mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL mapping_rollback");
        return false;
    }

    let Some((version, cap, ecap, validated)) = snapshot else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_hardware_capabilities");
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_CAPS_OK base={:#x} version={:#x} cap={:#x} ecap={:#x} width={} major={} minor={} uc=1 volatile=1 mapping_rollback=1 root_context=1 invalidation=1 control_writes=3 te=0 bme=0 dma=0\n",
        validated.register_base,
        version,
        cap,
        ecap,
        validated.maximum_guest_address_width,
        validated.major_version,
        validated.minor_version,
    ));
    true
}
