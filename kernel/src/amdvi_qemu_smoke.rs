//! Isolated QEMU-only AMD-Vi IVRS/scope, table and command-ring probe.
//!
//! The probe validates QEMU's firmware-selected AMD unit, submits a
//! device-table invalidation and completion wait, and never enables PCI
//! bus mastering or issues DMA.

use core::arch::asm;
use core::mem::ManuallyDrop;
use core::ptr::NonNull;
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

use crate::iommu_backend::{
    AMDVI_REG_COMMAND_BUFFER_BASE, AMDVI_REG_COMMAND_BUFFER_HEAD, AMDVI_REG_COMMAND_BUFFER_TAIL,
    AMDVI_REG_CONTROL, AMDVI_REG_DEVICE_TABLE_BASE, AMDVI_REG_EXTENDED_FEATURES, AMDVI_REG_STATUS,
    AmdViCommandBuffer, AmdViCommandPage, AmdViDeviceTable, IommuMmioWindow, IommuTablePage,
    PciFunction,
};
use crate::pmm_frame_batch::{FrameBatch, FrameSource};
use crate::{pci, pmm, serial};

const TEST_SLOT: u64 = 0x0000_4000_0000_6000;
const REGISTER_BYTES: usize = 0x3000;
const PAGE_BYTES: u64 = 4096;
const AMDVI_CONTROL_ENABLE: u64 = 1;
const AMDVI_CONTROL_COMMAND_BUFFER_ENABLE: u64 = 1 << 12;
const AMDVI_STATUS_COMMAND_BUFFER_RUNNING: u64 = 1 << 4;
const MAX_REGISTER_POLLS: usize = 1_000_000;
const DOMAIN_ID: u16 = 1;
const COMPLETION_MARKER: u64 = 0x574f_4c46_414d_4456;

struct PmmFrames;

// SAFETY: PMM returns unique aligned usable-RAM frames which remain owned by
// the active address space.
unsafe impl FrameAllocator<Size4KiB> for PmmFrames {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        Some(PhysFrame::containing_address(PhysAddr::new(
            pmm::allocate_frame()?,
        )))
    }
}

impl FrameSource for PmmFrames {
    fn allocate(&mut self) -> Option<u64> {
        pmm::allocate_frame()
    }

    fn release(&mut self, frame: u64) -> bool {
        pmm::free_frame(frame).is_ok()
    }
}

fn wait_command_head(window: &mut IommuMmioWindow<'_>, expected: u64) -> bool {
    for _ in 0..MAX_REGISTER_POLLS {
        if matches!(window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD), Ok(head) if head == expected) {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn program_test_device_and_invalidate(
    hhdm: u64,
    mapper: &OffsetPageTable<'_>,
    device: PciFunction,
    window: &mut IommuMmioWindow<'_>,
    original_device_table: u64,
    original_command_buffer: u64,
    original_control: u64,
) -> bool {
    const PROBE_FRAME_COUNT: usize = 4;
    let before = pmm::statistics().allocated_frames;
    let mut source = PmmFrames;
    let frames = match FrameBatch::<_, PROBE_FRAME_COUNT>::acquire(&mut source) {
        Ok(frames) => frames,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL frame_batch={error:?}\n"
            ));
            return false;
        }
    };
    let [device_table_phys, root_phys, command_phys, completion_phys] = *frames.frames();
    let mut pointers = [NonNull::<u8>::dangling(); PROBE_FRAME_COUNT];
    for (&physical, pointer) in frames.frames().iter().zip(&mut pointers) {
        let address = hhdm
            .checked_add(physical)
            .and_then(|address| VirtAddr::try_new(address).ok());
        let Some(address) = address.filter(|address| {
            address.is_aligned(PAGE_BYTES)
                && mapper
                    .translate_addr(*address)
                    .is_some_and(|mapped| mapped.as_u64() == physical)
        }) else {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL frame_mapping physical={physical:#x}\n"
            ));
            return false;
        };
        let Some(mapped) = NonNull::new(address.as_mut_ptr::<u8>()) else {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL frame_mapping_null");
            return false;
        };
        // SAFETY: PMM owns this unique frame in usable RAM, Limine maps
        // usable RAM writable, and the active HHDM translation was checked.
        unsafe { core::ptr::write_bytes(mapped.as_ptr(), 0, PAGE_BYTES as usize) };
        *pointer = mapped;
    }
    let [device_table_ptr, _, command_ptr, completion_ptr] = pointers;

    let physical_pages = [device_table_phys];
    // SAFETY: this is an aligned and zeroed frame exclusively owned by `frames`.
    let device_table_page = unsafe { &mut *device_table_ptr.cast::<IommuTablePage>().as_ptr() };
    let mut device_table = match AmdViDeviceTable::new(
        core::slice::from_mut(device_table_page),
        &physical_pages,
        device.segment,
        52,
    ) {
        Ok(table) => table,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL device_table={error:?}\n"
            ));
            return false;
        }
    };
    if let Err(error) = device_table.install_translation(
        device,
        DOMAIN_ID,
        root_phys,
        crate::iommu_backend::DmaPermissions {
            device_read: true,
            device_write: true,
        },
    ) {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL dte_prepare={error:?}\n"
        ));
        return false;
    }

    // SAFETY: this pointer is a unique PMM-owned, aligned ring frame.
    let command_page = unsafe { &mut *command_ptr.cast::<AmdViCommandPage>().as_ptr() };
    let mut commands =
        match AmdViCommandBuffer::new(command_page, command_phys, device.segment, 52, 0) {
            Ok(commands) => commands,
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_FAIL command_buffer={error:?}\n"
                ));
                return false;
            }
        };

    // SAFETY: this points to a unique PMM-owned frame; the command completion
    // descriptor is the only writer during this isolated BSP probe.
    let completion = completion_ptr.cast::<u64>().as_ptr();
    let device_table_base = device_table.register_value();
    let command_buffer_base = commands.register_value();
    let probe_control =
        original_control | AMDVI_CONTROL_ENABLE | AMDVI_CONTROL_COMMAND_BUFFER_ENABLE;
    // Once a frame address can be visible to the IOMMU, keep all four frames
    // allocated until the unit is stopped and the original registers verified.
    let frames = ManuallyDrop::new(frames);
    let bases_ok = window
        .write64(AMDVI_REG_DEVICE_TABLE_BASE, device_table_base)
        .is_ok()
        && window
            .write64(AMDVI_REG_COMMAND_BUFFER_BASE, command_buffer_base)
            .is_ok()
        && window.read64(AMDVI_REG_DEVICE_TABLE_BASE) == Ok(device_table_base)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_BASE) == Ok(command_buffer_base);
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_RING device_table={device_table_base:#x} command_base={command_buffer_base:#x} readback={}\n",
        u8::from(bases_ok),
    ));
    let setup_ok = bases_ok
        && window.write64(AMDVI_REG_CONTROL, probe_control).is_ok()
        && matches!(
            window.read64(AMDVI_REG_STATUS),
            Ok(status) if status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING != 0
        );

    let invalidation_ok = setup_ok
        && commands
            .invalidate_device_table_entry(device, 0)
            .is_ok_and(|tail| {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_device_table tail={tail:#x}\n",
                ));
                window
                    .write64(AMDVI_REG_COMMAND_BUFFER_TAIL, u64::from(tail))
                    .is_ok()
                    && wait_command_head(window, u64::from(tail))
            });
    let completion_tail = if invalidation_ok {
        let head = window
            .read64(AMDVI_REG_COMMAND_BUFFER_HEAD)
            .ok()
            .and_then(|head| u16::try_from(head).ok());
        head.and_then(|head| {
            commands
                .completion_wait(completion_phys, COMPLETION_MARKER, head)
                .ok()
        })
    } else {
        None
    };
    let completion_ok = completion_tail.is_some_and(|tail| {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_SUBMIT command=completion_wait tail={tail:#x}\n",
        ));
        window
            .write64(AMDVI_REG_COMMAND_BUFFER_TAIL, u64::from(tail))
            .is_ok()
            && wait_command_head(window, u64::from(tail))
            // SAFETY: QEMU has completed the ring command before advancing
            // the head; the completion address is aligned PMM-owned RAM.
            && unsafe { completion.read_volatile() } == COMPLETION_MARKER
    });

    let stopped = window.write64(AMDVI_REG_CONTROL, original_control).is_ok()
        && window.read64(AMDVI_REG_CONTROL) == Ok(original_control)
        && matches!(
            window.read64(AMDVI_REG_STATUS),
            Ok(status) if status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0
        );
    // The snapshot requires zero head and tail. Restore both after the ring is
    // disabled, since resetting the base need not reset MMIO readback.
    let restore_ok = stopped
        && window
            .write64(AMDVI_REG_COMMAND_BUFFER_BASE, original_command_buffer)
            .is_ok()
        && window
            .write64(AMDVI_REG_DEVICE_TABLE_BASE, original_device_table)
            .is_ok()
        && window.write64(AMDVI_REG_COMMAND_BUFFER_HEAD, 0).is_ok()
        && window.write64(AMDVI_REG_COMMAND_BUFFER_TAIL, 0).is_ok()
        && window.read64(AMDVI_REG_COMMAND_BUFFER_BASE) == Ok(original_command_buffer)
        && window.read64(AMDVI_REG_DEVICE_TABLE_BASE) == Ok(original_device_table)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD) == Ok(0)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_TAIL) == Ok(0);
    if !restore_ok {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL control_restore frames_retained=4");
        return false;
    }
    let released = ManuallyDrop::into_inner(frames).close();
    if released.released != PROBE_FRAME_COUNT
        || released.failed != 0
        || pmm::statistics().allocated_frames != before
    {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL frame_release={released:?}\n"
        ));
        return false;
    }
    serial::write_line("WOLFOS_QEMU_AMDVI_FRAMES_OK released=4 pmm_restored=1");
    if !invalidation_ok || !completion_ok {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL command_buffer_enable={} invalidation={} completion={}\n",
            u8::from(setup_ok),
            u8::from(invalidation_ok),
            u8::from(completion_ok),
        ));
        return false;
    }

    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_COMMANDS_OK dte_base={:#x} root={:#x} domain={} device={:04x}:{:02x}:{:02x}.{} invalidation=1 completion_wait=1 head={:#x} control_restored=1 bus_master=0\n",
        device_table_phys,
        root_phys,
        DOMAIN_ID,
        device.segment,
        device.bus,
        device.device,
        device.function,
        completion_tail.unwrap_or_default(),
    ));
    true
}

fn aperture_is_not_ram(base: u64, entries: &[&Entry]) -> bool {
    let Some(end) = base.checked_add(REGISTER_BYTES as u64) else {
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
    // SAFETY: IA32_PAT exists on x86-64; this reads it without modifying it.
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

fn unmap_register_window(
    mapper: &mut OffsetPageTable<'_>,
    base: u64,
    register_base: u64,
    mapped_pages: usize,
) -> bool {
    let mut valid = true;
    for index in (0..mapped_pages).rev() {
        let page =
            Page::<Size4KiB>::containing_address(VirtAddr::new(base + index as u64 * PAGE_BYTES));
        match mapper.unmap(page) {
            Ok((frame, flush)) => {
                flush.flush();
                valid &=
                    frame.start_address().as_u64() == register_base + index as u64 * PAGE_BYTES;
            }
            Err(_) => valid = false,
        }
    }
    valid
}

pub fn verify(
    hhdm: u64,
    entries: &[&Entry],
    register_base: u64,
    segment: u16,
    iommu_device_id: u16,
    edu_address: pci::PciAddress,
) -> bool {
    if segment != 0
        || register_base == 0
        || register_base & (PAGE_BYTES - 1) != 0
        || !aperture_is_not_ram(register_base, entries)
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_unit_aperture");
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled() || !pat_uc_mapping_supported() {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL unsafe_mmio_mapping_state");
        return false;
    }

    let (cr3_frame, _) = Cr3::read();
    let Some(pml4_va) = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_cr3_mapping");
        return false;
    };
    let Some(hhdm_va) = VirtAddr::try_new(hhdm).ok() else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_hhdm");
        return false;
    };
    let Some(hhdm_register_va) = hhdm
        .checked_add(register_base)
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_register_address");
        return false;
    };

    // SAFETY: boot remains BSP-only with interrupts disabled; CR3 and the
    // HHDM provide the active page-table root and RAM-only direct-map offset.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    let mut mapper = unsafe { OffsetPageTable::new(pml4, hhdm_va) };
    if mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
        || mapper
            .translate_addr(VirtAddr::new(TEST_SLOT + REGISTER_BYTES as u64 - 1))
            .is_some()
        || mapper.translate_addr(hhdm_register_va).is_some()
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL mapping_alias_or_slot_occupied");
        return false;
    }

    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let mut mapped_pages = 0;
    for index in 0..REGISTER_BYTES / PAGE_BYTES as usize {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(
            TEST_SLOT + index as u64 * PAGE_BYTES,
        ));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(
            register_base + index as u64 * PAGE_BYTES,
        ));
        // SAFETY: each vacant test page maps one reserved device-MMIO page
        // with UC/NX attributes and no HHDM alias.
        match unsafe { mapper.map_to(page, frame, flags, &mut PmmFrames) } {
            Ok(flush) => {
                flush.flush();
                mapped_pages += 1;
            }
            Err(_) => {
                let rollback_ok =
                    unmap_register_window(&mut mapper, TEST_SLOT, register_base, mapped_pages);
                serial::write_line(if rollback_ok {
                    "WOLFOS_QEMU_AMDVI_FAIL register_map"
                } else {
                    "WOLFOS_QEMU_AMDVI_FAIL register_map_rollback"
                });
                return false;
            }
        }
    }

    let mut probe_ok = false;
    let base = NonNull::new(TEST_SLOT as *mut u8);
    if let Some(base) = base {
        // SAFETY: the live pages form the exact reserved UC/NX aperture,
        // exclusive during this BSP-only probe; accesses stay within it.
        match unsafe { IommuMmioWindow::from_mapped(base, register_base, REGISTER_BYTES) } {
            Ok(mut window) => {
                let snapshot = (
                    window.read64(AMDVI_REG_DEVICE_TABLE_BASE),
                    window.read64(AMDVI_REG_COMMAND_BUFFER_BASE),
                    window.read64(AMDVI_REG_CONTROL),
                    window.read64(AMDVI_REG_EXTENDED_FEATURES),
                    window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD),
                    window.read64(AMDVI_REG_COMMAND_BUFFER_TAIL),
                    window.read64(AMDVI_REG_STATUS),
                );
                if let (
                    Ok(device_table),
                    Ok(command_buffer),
                    Ok(control),
                    Ok(extended_features),
                    Ok(command_head),
                    Ok(command_tail),
                    Ok(status),
                ) = snapshot
                {
                    let disabled =
                        control & (AMDVI_CONTROL_ENABLE | AMDVI_CONTROL_COMMAND_BUFFER_ENABLE) == 0
                            && status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0;
                    let values_valid = extended_features != u64::MAX
                        && device_table == 0
                        && command_buffer == 0
                        && command_head == 0
                        && command_tail == 0;
                    serial::write_fmt(format_args!(
                        "WOLFOS_QEMU_AMDVI_REGS base={:#x} iommu_device_id={:#x} dte_base={:#x} command_base={:#x} control={:#x} efr={:#x} head={:#x} tail={:#x} status={:#x}\n",
                        register_base,
                        iommu_device_id,
                        device_table,
                        command_buffer,
                        control,
                        extended_features,
                        command_head,
                        command_tail,
                        status,
                    ));
                    let device = PciFunction {
                        segment,
                        bus: edu_address.bus,
                        device: edu_address.device,
                        function: edu_address.function,
                    };
                    let pci_device_safe = pci::qemu_edu_config(edu_address).is_ok();
                    probe_ok = disabled
                        && values_valid
                        && pci_device_safe
                        && program_test_device_and_invalidate(
                            hhdm,
                            &mapper,
                            device,
                            &mut window,
                            device_table,
                            command_buffer,
                            control,
                        );
                }
            }
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_FAIL mmio_window={error:?}\n"
                ));
            }
        }
    }

    let rollback_ok = unmap_register_window(&mut mapper, TEST_SLOT, register_base, mapped_pages);
    if !rollback_ok
        || mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
        || mapper
            .translate_addr(VirtAddr::new(TEST_SLOT + REGISTER_BYTES as u64 - 1))
            .is_some()
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL mapping_rollback");
        return false;
    }
    if !probe_ok {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_register_snapshot");
        return false;
    }
    serial::write_line(
        "WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 dma=0 bus_master=0",
    );
    true
}
