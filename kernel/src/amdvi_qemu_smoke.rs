//! Isolated QEMU-only AMD-Vi DMA revocation proof.
//!
//! The probe validates QEMU's firmware-selected AMD unit, builds AMD-Vi I/O
//! page tables for the QEMU EDU device, and enables translation, the command
//! ring and the event log. It then shows that an authorized EDU transfer
//! works, that clearing the leaf alone leaves a usable stale translation,
//! and that after INVALIDATE_IOMMU_PAGES and a completion wait the same
//! transfer is denied by the IOMMU. Bus mastering is enabled only around
//! each transfer; the unit, registers and frames are restored afterwards.

use core::arch::asm;
use core::mem::ManuallyDrop;
use core::ptr::NonNull;
use core::sync::atomic::{Ordering, fence};
use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_FRAMEBUFFER, MEMMAP_USABLE,
};
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTableFlags, PhysFrame, Size4KiB,
    Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::iommu_backend::{
    AMDVI_CONTROL_EVENT_LOG_ENABLE, AMDVI_REG_COMMAND_BUFFER_BASE, AMDVI_REG_COMMAND_BUFFER_HEAD,
    AMDVI_REG_COMMAND_BUFFER_TAIL, AMDVI_REG_CONTROL, AMDVI_REG_DEVICE_TABLE_BASE,
    AMDVI_REG_EVENT_LOG_BASE, AMDVI_REG_EVENT_LOG_HEAD, AMDVI_REG_EVENT_LOG_TAIL,
    AMDVI_REG_EXTENDED_FEATURES, AMDVI_REG_STATUS, AMDVI_STATUS_COMMAND_BUFFER_RUNNING,
    AMDVI_STATUS_EVENT_LOG_RUNNING,
    AMDVI_STATUS_EVENT_OVERFLOW, AmdViCommandBuffer, AmdViCommandPage, AmdViDeviceTable,
    AmdViBasesVerified, AmdViEventLog, AmdViEventPage, AmdViShutdownTarget,
    AmdViUnitOwner, DeclaredUnit, DmaPageTables, DmaTablesApplied,
    DmaPermissions, DmaTableFormat, IommuError, IommuMmioWindow, IommuTablePage, PciFunction,
    claim_amdvi_unit, detach_amdvi_domain, drain_amdvi_dma_faults,
    enable_amdvi_unit_os_after_bases_verified,
    invalidate_amdvi_domain,
    publish_and_verify_amdvi_bases, revoke_amdvi_bases_verified, verify_amdvi_unit_shutdown,
    AmdViCompletionWord,
};
use crate::acpi_tables::{
    IvrsSpecialDevices, IvrsSpecialVariety, MAX_IVRS_SPECIAL_DEVICES, TranslatedEndpoint,
};
use crate::amdvi_ir::{AMDVI_BLOCKING_IRT_ENTRIES, AMDVI_IRT_MAX_LEN_FIELD, amdvi_blocking_irt_ok};
use crate::dma_protection::{
    DmaAccess, DmaDomain, DmaError, DmaPermissions as PolicyPermissions, DomainIdAllocator,
    InvalidationCompletion, PciDevice,
};
use crate::pmm_frame_batch::{FrameBatch, FrameSource};
use crate::{pci, pmm, serial};

const TEST_SLOT: u64 = 0x0000_4000_0000_6000;
pub(crate) const REGISTER_BYTES: usize = 0x3000;
const EDU_TEST_SLOT: u64 = TEST_SLOT + REGISTER_BYTES as u64;
const PAGE_BYTES: u64 = 4096;
const AMDVI_CONTROL_ENABLE: u64 = 1;
const AMDVI_CONTROL_COMMAND_BUFFER_ENABLE: u64 = 1 << 12;
pub(crate) const MAX_REGISTER_POLLS: usize = 1_000_000;
pub(crate) const DOMAIN_ID: u16 = 1;
pub(crate) const COMPLETION_MARKER: u64 = 0x574f_4c46_414d_4456;
const PROBE_FRAME_COUNT: usize = 13;
/// Two contiguous device-table pages cover every bus-0 requester ID
/// (0x00..=0xff). QEMU does not bound the device ID by the table size, so a
/// one-page table would let a 00:1f.x requester read past it.
pub(crate) const DEVICE_TABLE_PAGES: usize = 2;
pub(crate) const EVENT_LOG_RECORDS: usize = 256;
/// EDU completes a transfer after a 100 ms virtual-time timer; this bound
/// leaves a stuck transfer to fail inside the smoke, not at the host timeout.
const MAX_EDU_DMA_POLLS: usize = 10_000_000;
const PCI_COMMAND_MEMORY: u16 = 1 << 1;
const PCI_COMMAND_BUS_MASTER: u16 = 1 << 2;
const EDU_DMA_BUFFER: u64 = 0x40000;
const EDU_REG_DMA_SOURCE: usize = 0x80;
const EDU_REG_DMA_DESTINATION: usize = 0x88;
const EDU_REG_DMA_COUNT: usize = 0x90;
const EDU_REG_DMA_COMMAND: usize = 0x98;
const EDU_DMA_RUN: u32 = 1;
const EDU_DMA_TO_RAM: u32 = 1 << 1;
/// IOVA that is mapped, used, then revoked.
const REVOKED_IOVA: u64 = 0x2000;
/// Second IOVA for the same target frame, mapped for the whole proof, so a
/// buffer write there shows what the device last read.
const OBSERVER_IOVA: u64 = 0x3000;
const PATTERN_BYTES: usize = 16;
const PAYLOAD: [u8; PATTERN_BYTES] = *b"WolfOS DMA proof";
const SOURCE_OFFSET: usize = 0;
const COPY_OFFSET: usize = 64;
const OBSERVER_OFFSET: usize = 128;
const HAZARD_SOURCE_KEY: u8 = 0x55;
const HAZARD_COPY_KEY: u8 = 0xaa;
const STALE_SOURCE_KEY: u8 = 0x0f;
const STALE_COPY_KEY: u8 = 0xf0;
const OBSERVER_KEY: u8 = 0x33;
const DETACH_OBSERVER_KEY: u8 = 0x5a;
const _: () = assert!(OBSERVER_OFFSET + PATTERN_BYTES <= PAGE_BYTES as usize);

/// Register state the probe must restore exactly.
#[derive(Clone, Copy)]
pub(crate) struct RegisterSnapshot {
    device_table: u64,
    command_buffer: u64,
    event_log: u64,
    pub(crate) control: u64,
}

pub(crate) struct PmmFrames;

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
    type List<const N: usize> = [u64; N];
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

/// Submit one command followed by a completion wait, then require the IOMMU
/// to consume both and store `marker`. A completion wait completes only after
/// every earlier command, so the marker proves the first command finished.
pub(crate) fn submit_with_completion(
    window: &mut IommuMmioWindow<'_>,
    commands: &mut AmdViCommandBuffer<'_>,
    completion: *mut u64,
    completion_phys: u64,
    marker: u64,
    name: &str,
    command: impl FnOnce(&mut AmdViCommandBuffer<'_>, u16) -> Result<u16, IommuError>,
) -> bool {
    let Some(head) = window
        .read64(AMDVI_REG_COMMAND_BUFFER_HEAD)
        .ok()
        .and_then(|head| u16::try_from(head).ok())
    else {
        return false;
    };
    // SAFETY: `completion` is an aligned PMM-owned frame that only this BSP
    // probe and the IOMMU's completion store write.
    unsafe { completion.write_volatile(0) };
    let Ok(_) = command(commands, head) else {
        return false;
    };
    let Ok(tail) = commands.completion_wait(completion_phys, marker, head) else {
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_SUBMIT command={name} completion_wait=1 tail={tail:#x}\n",
    ));
    window
        .write64(AMDVI_REG_COMMAND_BUFFER_TAIL, u64::from(tail))
        .is_ok()
        && wait_command_head(window, u64::from(tail))
        // SAFETY: the IOMMU advanced the head past the completion wait.
        && unsafe { completion.read_volatile() } == marker
}

/// Complete one ledger request, already applied to the page tables
/// (ADR-0153), with sealed AMD-Vi domain-invalidation evidence (ADR-0152). A refused or timed-out invalidation is recorded
/// failed, so the ledger keeps the range reserved and denies access.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sealed_invalidate<const N: usize>(
    domain: &mut DmaDomain<N>,
    applied: DmaTablesApplied,
    device_table: &AmdViDeviceTable<'_>,
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    window: &mut IommuMmioWindow<'_>,
    commands: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    name: &str,
) -> Option<InvalidationCompletion> {
    let request = applied.request();
    match invalidate_amdvi_domain(
        owner,
        bases,
        window,
        commands,
        completion,
        completion_phys,
        device_table,
        applied,
        MAX_REGISTER_POLLS,
    ) {
        Ok(evidence) => match domain.record_invalidation_complete(evidence) {
            Ok(completion) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request={name} domain={} sealed=1 recorded=1\n",
                    request.domain_id(),
                ));
                Some(completion)
            }
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_FAIL ledger_{name}={error:?}\n"
                ));
                None
            }
        },
        Err(error) => {
            let _ = domain.record_invalidation_failed(request);
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL sealed_invalidation_{name}={error:?}\n"
            ));
            None
        }
    }
}

fn edu_read32(base: *mut u8, offset: usize) -> u32 {
    // SAFETY: caller provides the mapped UC EDU page; offset is in bounds.
    u32::from_le(unsafe { base.add(offset).cast::<u32>().read_volatile() })
}

fn edu_write32(base: *mut u8, offset: usize, value: u32) {
    // SAFETY: caller provides the mapped UC EDU page; offset is in bounds.
    unsafe { base.add(offset).cast::<u32>().write_volatile(value.to_le()) };
}

fn edu_write64(base: *mut u8, offset: usize, value: u64) {
    // SAFETY: caller provides the mapped UC EDU page; offset is in bounds.
    unsafe { base.add(offset).cast::<u64>().write_volatile(value.to_le()) };
}

/// Run one EDU DMA of `PATTERN_BYTES` and wait for the device to finish.
fn edu_transfer(edu_mmio: *mut u8, source: u64, destination: u64, command: u32) -> bool {
    if edu_read32(edu_mmio, EDU_REG_DMA_COMMAND) & EDU_DMA_RUN != 0 {
        return false;
    }
    edu_write64(edu_mmio, EDU_REG_DMA_SOURCE, source);
    edu_write64(edu_mmio, EDU_REG_DMA_DESTINATION, destination);
    edu_write64(edu_mmio, EDU_REG_DMA_COUNT, PATTERN_BYTES as u64);
    fence(Ordering::SeqCst);
    edu_write32(edu_mmio, EDU_REG_DMA_COMMAND, EDU_DMA_RUN | command);
    for _ in 0..MAX_EDU_DMA_POLLS {
        if edu_read32(edu_mmio, EDU_REG_DMA_COMMAND) & EDU_DMA_RUN == 0 {
            fence(Ordering::SeqCst);
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn pattern(key: u8) -> [u8; PATTERN_BYTES] {
    core::array::from_fn(|index| PAYLOAD[index] ^ key)
}

/// Bounded view of the pinned DMA target frame.
struct TargetFrame(*mut u8);

impl TargetFrame {
    fn write(&self, offset: usize, bytes: [u8; PATTERN_BYTES]) {
        for (index, value) in bytes.into_iter().enumerate() {
            // SAFETY: the frame is PMM-owned and pinned for the probe, and
            // every region offset plus PATTERN_BYTES stays inside it.
            unsafe { self.0.add(offset + index).write_volatile(value) };
        }
    }

    fn read(&self, offset: usize) -> [u8; PATTERN_BYTES] {
        // SAFETY: as for `write`; bus mastering is off while reading.
        core::array::from_fn(|index| unsafe { self.0.add(offset + index).read_volatile() })
    }
}

/// One EDU round trip: device read at `source_iova` into its buffer, device
/// write from the buffer to `copy_iova`, then a buffer write to the still
/// mapped observer IOVA that shows what the device read. Bus mastering is
/// enabled only for the transfers and verified off afterwards.
fn edu_round_trip(
    edu_address: pci::PciAddress,
    edu_command: u16,
    edu_mmio: *mut u8,
    source_iova: u64,
    copy_iova: u64,
) -> bool {
    let enabled = pci::qemu_edu_write_command(
        edu_address,
        edu_command | PCI_COMMAND_MEMORY | PCI_COMMAND_BUS_MASTER,
    );
    // The command register is written back even when enabling failed, so
    // bus mastering never stays on after this function returns true or false.
    let transferred = enabled
        && edu_transfer(edu_mmio, source_iova, EDU_DMA_BUFFER, 0)
        && edu_transfer(edu_mmio, EDU_DMA_BUFFER, copy_iova, EDU_DMA_TO_RAM)
        && edu_transfer(
            edu_mmio,
            EDU_DMA_BUFFER,
            OBSERVER_IOVA + OBSERVER_OFFSET as u64,
            EDU_DMA_TO_RAM,
        );
    let restored = pci::qemu_edu_write_command(edu_address, edu_command)
        && pci::qemu_edu_config(edu_address).is_ok_and(|current| current.command == edu_command);
    transferred && restored
}

/// Check the event log after the proof. Any record must be an I/O page fault
/// from the EDU requester at the revoked IOVA; anything else, or an
/// overflow, fails the proof. QEMU 8.2 logs nothing for a cleared leaf (its
/// page walk returns without a fault when a table entry reads as zero) and
/// never advances the tail register, so there `drained=0 records=0` is the
/// expected result and the denial itself is proven by the DMA checks. The
/// zeroed log page is scanned too, so a QEMU that starts logging such
/// faults, or logs anything unexpected, is visible in the output.
///
/// The drain goes through the production producer (ADR-0181), which
/// checks that this is the log the owner published and writes the head
/// back; its result is printed as FAULT_DRAIN.
fn event_log_is_clean(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    window: &mut IommuMmioWindow<'_>,
    log: &mut AmdViEventLog<'_>,
    event_page: *const AmdViEventPage,
    device: PciFunction,
) -> bool {
    let requester =
        (u64::from(device.bus) << 8) | (u64::from(device.device) << 3) | u64::from(device.function);
    let (Ok(status), Ok(tail)) = (
        window.read64(AMDVI_REG_STATUS),
        window.read64(AMDVI_REG_EVENT_LOG_TAIL),
    ) else {
        return false;
    };
    let mut clean = status & AMDVI_STATUS_EVENT_OVERFLOW == 0;
    let mut faults_ok = true;
    let drain = drain_amdvi_dma_faults(owner, bases, window, log, EVENT_LOG_RECORDS, |logged| {
        let fault = logged.fault();
        faults_ok &= logged.register_base() == owner.register_base()
            && fault.requester == device
            && fault.address & !0xfff == REVOKED_IOVA;
    });
    let drained = match drain {
        Ok(drain) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAULT_DRAIN bound=1 faults={} other={} overflowed={} truncated={} head={:#x}\n",
                drain.faults,
                drain.other,
                u8::from(drain.overflowed),
                u8::from(drain.truncated),
                log.head(),
            ));
            clean &= faults_ok && drain.other == 0 && !drain.truncated;
            drain.faults + drain.other
        }
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL fault_drain={error:?}\n"));
            clean = false;
            0
        }
    };
    let mut scanned = 0;
    for index in 0..EVENT_LOG_RECORDS {
        // SAFETY: bounded read of the pinned event-log frame; the event log
        // is still enabled but no DMA is running and bus mastering is off.
        let raw: [u64; 2] =
            unsafe { core::ptr::read_volatile(event_page.cast::<[u64; 2]>().add(index)) };
        if raw == [0, 0] {
            continue;
        }
        scanned += 1;
        let matches =
            raw[0] >> 60 == 2 && raw[0] & 0xffff == requester && raw[1] & !0xfff == REVOKED_IOVA;
        clean &= matches;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_EVENT index={index} word0={:#018x} word1={:#018x} io_page_fault_at_revoked_iova={}\n",
            raw[0],
            raw[1],
            u8::from(matches),
        ));
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_EVENT_LOG status={status:#x} overflow={} tail={tail:#x} drained={drained} records={scanned} clean={}\n",
        u8::from(status & AMDVI_STATUS_EVENT_OVERFLOW != 0),
        u8::from(clean),
    ));
    clean
}

/// ADR-0156: retire the revoked domain, detach the EDU with the sealed
/// AMD-Vi producer, and return the id only with that evidence. The
/// observer IOVA is still mapped in the I/O page tables and was written by
/// the EDU just before, so its translation is likely in the unit's IOTLB;
/// after the detach a write to it must change nothing. With the whole
/// device blocked a denied read cannot be observed (the EDU buffer is not
/// readable from the CPU), so only the write is checked here; the DTE
/// encoding that denies both is pinned by host tests.
#[allow(clippy::too_many_arguments)]
fn release_detached_domain_id(
    domain: DmaDomain<1>,
    ids: &mut DomainIdAllocator<1>,
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    window: &mut IommuMmioWindow<'_>,
    commands: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device_table: &mut AmdViDeviceTable<'_>,
    tables: &DmaPageTables<'_>,
    device: PciFunction,
    target_phys: u64,
    read_write: DmaPermissions,
    target: &TargetFrame,
    edu_address: pci::PciAddress,
    edu_command: u16,
    edu_mmio: *mut u8,
) -> bool {
    // While the id is leased the one-id allocator has nothing to give.
    if ids.allocate() != Err(DmaError::DomainIdsExhausted) {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL domain_release=allocator_not_exhausted");
        return false;
    }
    let retired = match domain.retire() {
        Ok(retired) if retired.domain_id() == DOMAIN_ID => retired,
        Ok(_) => {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL domain_release=wrong_id");
            return false;
        }
        Err((_, error)) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL domain_retire={error:?}\n"));
            return false;
        }
    };
    let detached = match detach_amdvi_domain(
        owner,
        bases,
        window,
        commands,
        completion,
        completion_phys,
        device_table,
        retired.detach_target(),
        tables.root_address(),
        MAX_REGISTER_POLLS,
    ) {
        Ok(detached) => detached,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL detach={error:?}\n"));
            return false;
        }
    };
    let blocked = device_table.is_blocked(device);
    let still_mapped = tables.contains_mapping(device, OBSERVER_IOVA, target_phys, read_write);
    // The EDU buffer still holds what the stale-rejection step wrote to the
    // observer; a write that got through would replace the new key with it.
    let buffered = target.read(OBSERVER_OFFSET);
    let key = pattern(DETACH_OBSERVER_KEY);
    target.write(OBSERVER_OFFSET, key);
    let enabled = pci::qemu_edu_write_command(
        edu_address,
        edu_command | PCI_COMMAND_MEMORY | PCI_COMMAND_BUS_MASTER,
    );
    let transferred = enabled
        && edu_transfer(
            edu_mmio,
            EDU_DMA_BUFFER,
            OBSERVER_IOVA + OBSERVER_OFFSET as u64,
            EDU_DMA_TO_RAM,
        );
    let restored = pci::qemu_edu_write_command(edu_address, edu_command)
        && pci::qemu_edu_config(edu_address).is_ok_and(|current| current.command == edu_command);
    let write_denied = buffered != key && target.read(OBSERVER_OFFSET) == key;
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_DOMAIN_DETACHED domain={} unit={:#x} dte_blocked={} invalidate_devtab=1 invalidate_pages=1 completion_wait=1 sealed=1 table_still_maps_observer={} observer_write_denied={} bus_master=0\n",
        retired.domain_id(),
        detached.register_base(),
        u8::from(blocked),
        u8::from(still_mapped),
        u8::from(write_denied),
    ));
    if !(blocked && still_mapped && transferred && restored && write_denied) {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL detach_proof blocked={} still_mapped={} transferred={} restored={} write_denied={}\n",
            u8::from(blocked),
            u8::from(still_mapped),
            u8::from(transferred),
            u8::from(restored),
            u8::from(write_denied),
        ));
        return false;
    }
    if let Err(error) = ids.release(retired, detached).map(drop) {
        serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL domain_release={error:?}\n"));
        return false;
    }
    match ids.allocate() {
        Ok(reused) if reused.domain_id() == DOMAIN_ID => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_DOMAIN_RETIRED domain={DOMAIN_ID} outstanding=0 released=1 released_only_after_detach=1 reused=1\n",
            ));
            true
        }
        other => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL domain_reuse={other:?}\n"));
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
/// The distinct IVRS I/O APIC requester ids behind this unit: the entries
/// whose interrupts stay untranslated (IV=0) while every other covered
/// entry points at the blocking table (ADR-0179).
pub(crate) fn ioapic_requesters(
    ivrs_specials: &Option<IvrsSpecialDevices>,
    segment: u16,
    register_base: u64,
) -> ([u16; MAX_IVRS_SPECIAL_DEVICES], usize) {
    let mut ioapic_ids = [0u16; MAX_IVRS_SPECIAL_DEVICES];
    let mut ioapic_count = 0usize;
    for special in ivrs_specials.iter().flat_map(|specials| specials.iter()) {
        if special.variety() == IvrsSpecialVariety::IoApic
            && special.segment() == segment
            && special.unit_base() == register_base
            && !ioapic_ids[..ioapic_count].contains(&special.device_id())
        {
            ioapic_ids[ioapic_count] = special.device_id();
            ioapic_count += 1;
        }
    }
    (ioapic_ids, ioapic_count)
}

/// The unit's registers as read before the proof touches it.
pub(crate) struct UnitRegisters {
    pub(crate) snapshot: RegisterSnapshot,
    pub(crate) extended_features: u64,
    pub(crate) command_head: u64,
    pub(crate) command_tail: u64,
    pub(crate) status: u64,
    event_head: u64,
    event_tail: u64,
}

impl UnitRegisters {
    pub(crate) fn read(window: &mut IommuMmioWindow<'_>) -> Option<Self> {
        Some(Self {
            snapshot: RegisterSnapshot {
                device_table: window.read64(AMDVI_REG_DEVICE_TABLE_BASE).ok()?,
                command_buffer: window.read64(AMDVI_REG_COMMAND_BUFFER_BASE).ok()?,
                event_log: window.read64(AMDVI_REG_EVENT_LOG_BASE).ok()?,
                control: window.read64(AMDVI_REG_CONTROL).ok()?,
            },
            extended_features: window.read64(AMDVI_REG_EXTENDED_FEATURES).ok()?,
            command_head: window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD).ok()?,
            command_tail: window.read64(AMDVI_REG_COMMAND_BUFFER_TAIL).ok()?,
            status: window.read64(AMDVI_REG_STATUS).ok()?,
            event_head: window.read64(AMDVI_REG_EVENT_LOG_HEAD).ok()?,
            event_tail: window.read64(AMDVI_REG_EVENT_LOG_TAIL).ok()?,
        })
    }

    /// Translation, the command buffer and the event log off, nothing
    /// running or overflowed, and no base, head or tail programmed.
    pub(crate) fn idle(&self) -> bool {
        let disabled = self.snapshot.control
            & (AMDVI_CONTROL_ENABLE
                | AMDVI_CONTROL_COMMAND_BUFFER_ENABLE
                | AMDVI_CONTROL_EVENT_LOG_ENABLE)
            == 0
            && self.status
                & (AMDVI_STATUS_COMMAND_BUFFER_RUNNING
                    | AMDVI_STATUS_EVENT_LOG_RUNNING
                    | AMDVI_STATUS_EVENT_OVERFLOW)
                == 0;
        disabled
            && self.extended_features != u64::MAX
            && self.snapshot.device_table == 0
            && self.snapshot.command_buffer == 0
            && self.command_head == 0
            && self.command_tail == 0
            && self.snapshot.event_log == 0
            && self.event_head == 0
            && self.event_tail == 0
    }
}

/// Why [`stop_unit`] left the unit as it was.
pub(crate) enum StopFailure {
    /// CONTROL, the running bits, a base, head or tail did not come back.
    Restore,
    /// The sealed shutdown check refused.
    Shutdown(IommuError),
}

/// With the device already off the bus: restore CONTROL, wait for the
/// command buffer and event log to stop, restore the bases, heads and
/// tails, then take the sealed shutdown proof (a readback-only re-check of
/// CONTROL, STATUS, bases and rings). Only its success lets the caller
/// release the frames; on any failure they stay pinned and dropping the
/// owner poisons the unit against any later claim. Returns the unit base.
pub(crate) fn stop_unit(
    owner: &mut AmdViUnitOwner,
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    original: RegisterSnapshot,
) -> Result<u64, StopFailure> {
    let control_restored = window.write64(AMDVI_REG_CONTROL, original.control).is_ok()
        && window.read64(AMDVI_REG_CONTROL) == Ok(original.control);
    let mut stopped = control_restored;
    if stopped {
        // Bounded poll for the running bits to clear: a slow unit
        // must not be declared stopped on a single sample, and
        // exhausting the budget still fails closed (frames stay
        // retained below).
        stopped = false;
        for _ in 0..MAX_REGISTER_POLLS {
            if matches!(
                window.read64(AMDVI_REG_STATUS),
                Ok(status) if status
                    & (AMDVI_STATUS_COMMAND_BUFFER_RUNNING | AMDVI_STATUS_EVENT_LOG_RUNNING)
                    == 0
            ) {
                stopped = true;
                break;
            }
            core::hint::spin_loop();
        }
    }
    // The snapshot requires zero heads and tails. Restore them after the
    // unit is disabled, since resetting a base need not reset MMIO readback.
    let restore_ok = stopped
        && window
            .write64(AMDVI_REG_COMMAND_BUFFER_BASE, original.command_buffer)
            .is_ok()
        && window
            .write64(AMDVI_REG_DEVICE_TABLE_BASE, original.device_table)
            .is_ok()
        && window
            .write64(AMDVI_REG_EVENT_LOG_BASE, original.event_log)
            .is_ok()
        && window.write64(AMDVI_REG_COMMAND_BUFFER_HEAD, 0).is_ok()
        && window.write64(AMDVI_REG_COMMAND_BUFFER_TAIL, 0).is_ok()
        && window.write64(AMDVI_REG_EVENT_LOG_HEAD, 0).is_ok()
        && window.write64(AMDVI_REG_EVENT_LOG_TAIL, 0).is_ok()
        && window.read64(AMDVI_REG_COMMAND_BUFFER_BASE) == Ok(original.command_buffer)
        && window.read64(AMDVI_REG_DEVICE_TABLE_BASE) == Ok(original.device_table)
        && window.read64(AMDVI_REG_EVENT_LOG_BASE) == Ok(original.event_log)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD) == Ok(0)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_TAIL) == Ok(0)
        && window.read64(AMDVI_REG_EVENT_LOG_HEAD) == Ok(0)
        && window.read64(AMDVI_REG_EVENT_LOG_TAIL) == Ok(0);
    if !restore_ok {
        return Err(StopFailure::Restore);
    }
    verify_amdvi_unit_shutdown(
        owner,
        window,
        unit,
        AmdViShutdownTarget {
            control: original.control,
            device_table_base: original.device_table,
            command_buffer_base: original.command_buffer,
            event_log_base: original.event_log,
        },
        MAX_REGISTER_POLLS,
    )
    .map(|shutdown| shutdown.register_base())
    .map_err(StopFailure::Shutdown)
}

/// Install the one translated device's DTE and read it back, check that
/// every other covered device id holds the blocking entry (ADR-0175), and
/// point every covered entry but the IVRS I/O APIC requesters at the
/// shared table of zero IRTEs (ADR-0179), all before the unit is enabled.
/// `name` names the device in the log.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_device_table(
    device_table: &mut AmdViDeviceTable<'_>,
    device: PciFunction,
    root: u64,
    read_write: DmaPermissions,
    blocking_irt: &[u32],
    blocking_irt_phys: u64,
    interrupt_exempt: &[u16],
    name: &str,
) -> bool {
    if let Err(error) =
        device_table.install_translation(device, DOMAIN_ID, root, read_write)
    {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL dte_prepare={error:?}\n"
        ));
        return false;
    }
    // Audit readback: the installed DTE must exactly match the
    // encoding for this device, domain, root and permissions.
    if !device_table.contains_translation(device, DOMAIN_ID, root, read_write) {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL dte_prepare=CorruptTable");
        return false;
    }
    // Default deny (ADR-0175): every other device id the table covers
    // holds the blocking entry, so no device but this one is translated
    // or passed through once the unit is enabled.
    let covered = device_table.covered_device_ids();
    match device_table.default_deny_audit() {
        Some(1) => serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered={covered} blocked={} installed=1 untranslated=0\n",
            covered - 1
        )),
        other => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL default_deny={other:?}\n"
            ));
            return false;
        }
    }
    // ADR-0179: every covered entry but the IVRS I/O APIC requester
    // ids points its interrupts at one shared table of 512 zero IRTEs
    // (RemapEn=0), installed before the unit is enabled, so no
    // device's MSI is forwarded untranslated at IV=0 once it is.
    if !amdvi_blocking_irt_ok(blocking_irt) {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL interrupt_block=table_not_zero");
        return false;
    }
    let blocked = match device_table.block_interrupts(blocking_irt_phys, interrupt_exempt) {
        Ok(blocked) => blocked,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL interrupt_block={error:?}\n"
            ));
            return false;
        }
    };
    let exempt_ok = interrupt_exempt.iter().all(|&id| {
        device_table.interrupts_untranslated(PciFunction {
            segment: device.segment,
            bus: (id >> 8) as u8,
            device: ((id >> 3) & 0x1f) as u8,
            function: (id & 7) as u8,
        })
    });
    match device_table.interrupt_audit(blocking_irt_phys) {
        Some(audit)
            if exempt_ok
                && audit.blocking == blocked
                && audit.own == 0
                && audit.untranslated == interrupt_exempt.len()
                && blocked + interrupt_exempt.len() == covered
                && device_table.interrupt_table(device)
                    == Some((blocking_irt_phys, AMDVI_IRT_MAX_LEN_FIELD)) =>
        {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table={blocking_irt_phys:#x} len_field={AMDVI_IRT_MAX_LEN_FIELD} entries={AMDVI_BLOCKING_IRT_ENTRIES} zeroed=1 covered={covered} blocking={} own=0 untranslated={} {name}_on_blocking=1 before_enable=1\n",
                audit.blocking, audit.untranslated,
            ));
            for &id in interrupt_exempt {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_INTERRUPT_EXEMPT device_id={id:#x} source=ivrs_ioapic iv=0\n"
                ));
            }
        }
        other => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL interrupt_audit={other:?} exempt_ok={}\n",
                u8::from(exempt_ok)
            ));
            return false;
        }
    }
    true
}

fn prove_dma_revocation(
    hhdm: u64,
    mapper: &mut OffsetPageTable<'_>,
    entries: &[&Entry],
    device: PciFunction,
    endpoint: TranslatedEndpoint,
    edu_address: pci::PciAddress,
    edu_command: u16,
    edu_mmio: *mut u8,
    window: &mut IommuMmioWindow<'_>,
    original: RegisterSnapshot,
    interrupt_exempt: &[u16],
    ioapic_route: ioapic_stage::IoApicRoute,
) -> bool {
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
    let [
        device_table_phys,
        device_table_next_phys,
        l4_phys,
        l3_phys,
        l2_phys,
        l1_phys,
        command_phys,
        completion_phys,
        event_phys,
        target_phys,
        irt_phys,
        blocking_irt_phys,
        ioapic_irt_phys,
    ] = *frames.frames();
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
    let [
        device_table_ptr,
        _,
        l4_ptr,
        l3_ptr,
        l2_ptr,
        l1_ptr,
        command_ptr,
        completion_ptr,
        event_ptr,
        target_ptr,
        irt_ptr,
        blocking_irt_ptr,
        ioapic_irt_ptr,
    ] = pointers;

    let physical_pages = [device_table_phys, device_table_next_phys];
    if device_table_phys.checked_add(PAGE_BYTES) != Some(device_table_next_phys) {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL device_table_not_contiguous first={device_table_phys:#x} second={device_table_next_phys:#x}\n"
        ));
        return false;
    }
    // SAFETY: the two device-table frames are physically contiguous, so the
    // HHDM maps them contiguously. Each pointer below is an aligned, zeroed
    // frame exclusively owned by `frames` and used through one view only.
    let device_table_pages = unsafe {
        core::slice::from_raw_parts_mut(
            device_table_ptr.cast::<IommuTablePage>().as_ptr(),
            DEVICE_TABLE_PAGES,
        )
    };
    let mut device_table =
        match AmdViDeviceTable::new(device_table_pages, &physical_pages, device.segment, 52) {
            Ok(table) => table,
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_FAIL device_table={error:?}\n"
                ));
                return false;
            }
        };
    let table_phys = [l4_phys, l3_phys, l2_phys, l1_phys];
    // SAFETY: as above, four distinct page-table frames.
    let mut table_pages = unsafe {
        [
            &mut *l4_ptr.cast::<IommuTablePage>().as_ptr(),
            &mut *l3_ptr.cast::<IommuTablePage>().as_ptr(),
            &mut *l2_ptr.cast::<IommuTablePage>().as_ptr(),
            &mut *l1_ptr.cast::<IommuTablePage>().as_ptr(),
        ]
    };
    let read_write = DmaPermissions {
        device_read: true,
        device_write: true,
    };
    let mut tables = match DmaPageTables::with_format(
        DmaTableFormat::AmdViMode4,
        device,
        &mut table_pages,
        &table_phys,
        52,
    )
    .and_then(|mut tables| {
        // ADR-0153: only the observer alias is mapped directly. The revoked
        // IOVA is the ledgered mapping and reaches the tables through
        // `DmaPageTables::apply`, right before its sealed invalidation.
        tables.map_page(device, OBSERVER_IOVA, target_phys, read_write)?;
        // Audit readback: the walk must end at exactly the leaf map_page
        // just wrote.
        if !tables.contains_mapping(device, OBSERVER_IOVA, target_phys, read_write) {
            return Err(IommuError::CorruptTable);
        }
        Ok(tables)
    }) {
        Ok(tables) => tables,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL page_tables={error:?}\n"
            ));
            return false;
        }
    };
    // SAFETY: the frame is PMM-owned, zeroed and HHDM-mapped above; the
    // OS only reads it, and 512 four-byte IRTEs fill half of it.
    let blocking_irt = unsafe {
        core::slice::from_raw_parts(blocking_irt_ptr.cast::<u32>().as_ptr(), AMDVI_BLOCKING_IRT_ENTRIES)
    };
    if !prepare_device_table(
        &mut device_table,
        device,
        tables.root_address(),
        read_write,
        blocking_irt,
        blocking_irt_phys,
        interrupt_exempt,
        "edu",
    ) {
        return false;
    }

    // SAFETY: unique PMM-owned, aligned ring frame.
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
    // SAFETY: unique PMM-owned, aligned event-log frame.
    let event_page = event_ptr.cast::<AmdViEventPage>();
    let mut event_log = match AmdViEventLog::new(
        unsafe { &mut *event_page.as_ptr() },
        event_phys,
        device.segment,
        52,
    ) {
        Ok(log) => log,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL event_log={error:?}\n"));
            return false;
        }
    };
    let completion = completion_ptr.cast::<u64>().as_ptr();
    let target = TargetFrame(target_ptr.as_ptr());

    let device_table_base = device_table.register_value();
    let command_buffer_base = commands.register_value();
    let event_log_base = event_log.register_value();
    let unit = DeclaredUnit {
        segment: device.segment,
        register_base: window.physical_base(),
        physical_address_width: 52,
    };
    // Exclusive ownership of the unit before any base write: every
    // publish, gated enable, revoke and shutdown check below needs
    // it, so none of them can interleave with another owner's.
    // Nothing has been published yet, so frames still drop normally.
    let mut owner = match claim_amdvi_unit(unit) {
        Ok(owner) => owner,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL owner={error:?}\n"));
            return false;
        }
    };
    // Once a frame address can be visible to the IOMMU, keep every frame
    // allocated until the unit is stopped and the original registers verified.
    let frames = ManuallyDrop::new(frames);
    let bases = publish_and_verify_amdvi_bases(
        &mut owner,
        window,
        unit,
        device_table_base,
        command_buffer_base,
        event_log_base,
    );
    let bases_ok = bases.is_ok();
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_RING device_table={device_table_base:#x} command_base={command_buffer_base:#x} event_log_base={event_log_base:#x} readback={}\n",
        u8::from(bases_ok),
    ));
    // Runtime enable through the production producer, gated on
    // the sealed base-verification token: fresh disabled CONTROL
    // readback (preserved verbatim apart from the enable bits),
    // bounded IommuEn readback poll. The gated producer re-reads
    // the bases and refuses with zero CONTROL writes if they no
    // longer match, restoring the fail-closed ordering (never
    // enable against unverified bases).
    let enable = match &bases {
        Ok(verified) => enable_amdvi_unit_os_after_bases_verified(
            &mut owner,
            window,
            unit,
            AMDVI_CONTROL_COMMAND_BUFFER_ENABLE | AMDVI_CONTROL_EVENT_LOG_ENABLE,
            MAX_REGISTER_POLLS,
            *verified,
        ),
        Err(error) => Err(*error),
    };
    if let Err(error) = &enable {
        serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL enable={error:?}\n"));
    }
    let setup_ok = bases_ok
        && enable.is_ok()
        && matches!(
            window.read64(AMDVI_REG_STATUS),
            Ok(status) if status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING != 0
                && status & AMDVI_STATUS_EVENT_LOG_RUNNING != 0
        );

    // ADR-0152: the revoked IOVA is a ledgered mapping of a DmaDomain bound
    // to the IVRS-resolved endpoint and a domain id leased from this unit.
    // Its publish and revoke complete only with sealed AMD-Vi
    // domain-invalidation evidence. The observer IOVA aliases the same
    // frame for the proof only; the ledger refuses physical aliases, so it
    // is not ledgered.
    // SAFETY: aligned PMM-owned completion frame; `AmdViCompletionWord` is
    // a repr(C, align(8)) cell over one u64 that only this probe and the
    // IOMMU's completion store write.
    let completion_word = unsafe { &*completion_ptr.cast::<AmdViCompletionWord>().as_ptr() };
    let policy_device = PciDevice {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    };
    // ADR-0156: the allocator outlives the domain, so the id can be
    // returned only with detach evidence once the device is blocked.
    let mut domain_ids = DomainIdAllocator::<1>::new(unit.register_base, DOMAIN_ID);
    let mut ledger = domain_ids
        .as_mut()
        .map_err(|error| *error)
        .and_then(|ids| ids.allocate())
        .and_then(|lease| DmaDomain::<1>::new(&endpoint, lease, 48))
        .and_then(|mut domain| {
            let (lease, request) = domain.map(
                REVOKED_IOVA,
                target_phys,
                PAGE_BYTES,
                PolicyPermissions { device_read: true, device_write: true },
            )?;
            Ok((domain, lease, request))
        });
    if let Err(error) = &ledger {
        serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL ledger={error:?}\n"));
    }

    // Publish the DTE, then complete the ledger publish with a sealed
    // whole-domain invalidation before the device may issue DMA.
    let published = setup_ok
        && submit_with_completion(
            window,
            &mut commands,
            completion,
            completion_phys,
            COMPLETION_MARKER,
            "invalidate_device_table",
            |commands, head| commands.invalidate_device_table_entry(device, head),
        )
        && match (&mut ledger, &bases) {
            (Ok((domain, _, request)), Ok(verified)) => match tables.apply(*request) {
                Ok(applied) => sealed_invalidate(
                    domain,
                    applied,
                    &device_table,
                    &owner,
                    verified,
                    window,
                    &mut commands,
                    completion_word,
                    completion_phys,
                    "publish",
                ) == Some(InvalidationCompletion::Published)
                    && domain.permits_access(policy_device, REVOKED_IOVA, PAGE_BYTES, DmaAccess::DeviceRead),
                Err(error) => {
                    let _ = domain.record_invalidation_failed(*request);
                    serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL apply_publish={error:?}\n"));
                    false
                }
            },
            _ => false,
        };

    // 1. Authorized DMA through the live translation.
    let copy_iova = REVOKED_IOVA + COPY_OFFSET as u64;
    let authorized = published && {
        target.write(SOURCE_OFFSET, PAYLOAD);
        target.write(COPY_OFFSET, [0; PATTERN_BYTES]);
        target.write(OBSERVER_OFFSET, [0; PATTERN_BYTES]);
        edu_round_trip(edu_address, edu_command, edu_mmio, REVOKED_IOVA, copy_iova)
            && target.read(COPY_OFFSET) == PAYLOAD
            && target.read(OBSERVER_OFFSET) == PAYLOAD
    };
    if authorized {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_AUTHORIZED_DMA_OK iova={REVOKED_IOVA:#x} observer_iova={OBSERVER_IOVA:#x} domain={DOMAIN_ID}\n",
        ));
    }

    // ADR-0152: revocation starts in the ledger. The unmap reserves the
    // range as pending until sealed invalidation evidence completes it, and
    // only then is the leaf cleared.
    let revoke_request = if authorized {
        match &mut ledger {
            Ok((domain, lease, _)) => match domain.unmap(*lease) {
                Ok(request) => Some(request),
                Err(error) => {
                    serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL ledger_unmap={error:?}\n"));
                    None
                }
            },
            Err(_) => None,
        }
    } else {
        None
    };

    // 2. Hazard control: clear the leaf without invalidating. A cached
    // translation that is still used shows the proof is not vacuous. The
    // leaf is cleared by applying the ledger's revoke to the tables
    // (ADR-0153), whose result is what the sealed invalidation consumes.
    let revoke_applied = revoke_request.and_then(|request| match tables.apply(request) {
        Ok(applied) => Some(applied),
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL apply_revoke={error:?}\n"));
            None
        }
    });
    let leaf_cleared = revoke_applied.is_some()
        && !tables.contains_mapping(device, REVOKED_IOVA, target_phys, read_write);
    let hazard_observed = leaf_cleared
        && {
            target.write(SOURCE_OFFSET, pattern(HAZARD_SOURCE_KEY));
            target.write(COPY_OFFSET, pattern(HAZARD_COPY_KEY));
            target.write(OBSERVER_OFFSET, pattern(OBSERVER_KEY));
            let transferred =
                edu_round_trip(edu_address, edu_command, edu_mmio, REVOKED_IOVA, copy_iova);
            let copy = target.read(COPY_OFFSET);
            let observer = target.read(OBSERVER_OFFSET);
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_STALE_HAZARD leaf_cleared=1 invalidated=0 stale_read_used={} stale_write_used={}\n",
                u8::from(observer == pattern(HAZARD_SOURCE_KEY)),
                u8::from(copy == pattern(HAZARD_SOURCE_KEY)),
            ));
            transferred && copy == pattern(HAZARD_SOURCE_KEY) && observer == copy
        };

    // 3. Revocation: invalidate the IOVA and wait for completion, then the
    // exact stale transfer pair must be denied by the IOMMU itself. QEMU 8.2
    // flushes the whole domain for INVALIDATE_IOMMU_PAGES and ignores the
    // address, so the per-IOVA encoding is covered by the host unit test.
    // ADR-0152: the revoke goes through the ledger; its sealed whole-domain
    // invalidation is what completes it.
    let invalidated = hazard_observed
        && match (&mut ledger, &bases, revoke_applied) {
            (Ok((domain, _, _)), Ok(verified), Some(applied)) => {
                let revoked = sealed_invalidate(
                    domain,
                    applied,
                    &device_table,
                    &owner,
                    verified,
                    window,
                    &mut commands,
                    completion_word,
                    completion_phys,
                    "revoke",
                );
                let range_released = match revoked {
                    Some(InvalidationCompletion::Revoked(range)) => {
                        range.into_physical_range() == (target_phys, PAGE_BYTES)
                    }
                    _ => false,
                };
                let policy_denies = !domain.permits_access(
                    policy_device,
                    REVOKED_IOVA,
                    PAGE_BYTES,
                    DmaAccess::DeviceRead,
                ) && !domain.permits_access(
                    policy_device,
                    REVOKED_IOVA,
                    PAGE_BYTES,
                    DmaAccess::DeviceWrite,
                );
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_DOMAIN_LEDGER endpoint=ivrs domain={DOMAIN_ID} published=1 revoked={} policy_denies_revoked={}\n",
                    u8::from(range_released),
                    u8::from(policy_denies),
                ));
                range_released && policy_denies
            }
            _ => false,
        };
    let stale_denied = invalidated
        && {
            target.write(SOURCE_OFFSET, pattern(STALE_SOURCE_KEY));
            target.write(COPY_OFFSET, pattern(STALE_COPY_KEY));
            target.write(OBSERVER_OFFSET, pattern(OBSERVER_KEY));
            let transferred =
                edu_round_trip(edu_address, edu_command, edu_mmio, REVOKED_IOVA, copy_iova);
            let source = target.read(SOURCE_OFFSET);
            let copy = target.read(COPY_OFFSET);
            let observer = target.read(OBSERVER_OFFSET);
            let observer_written = observer != pattern(OBSERVER_KEY);
            let read_denied = observer != pattern(STALE_SOURCE_KEY);
            let write_denied = copy == pattern(STALE_COPY_KEY);
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_STALE_REJECT invalidated=1 completion_wait=1 observer_written={} stale_read_denied={} stale_write_denied={} source_intact={}\n",
                u8::from(observer_written),
                u8::from(read_denied),
                u8::from(write_denied),
                u8::from(source == pattern(STALE_SOURCE_KEY)),
            ));
            transferred
                && observer_written
                && read_denied
                && write_denied
                && source == pattern(STALE_SOURCE_KEY)
        };
    let events_clean = stale_denied
        && match &bases {
            Ok(bases) => {
                event_log_is_clean(&owner, bases, window, &mut event_log, event_page.as_ptr(), device)
            }
            Err(_) => false,
        };

    // ADR-0178: with the EDU's translation still live, show its MSI
    // passing untranslated while IV=0, remapped through one valid
    // IRTE, and blocked once that IRTE is invalid.
    let msi_ok = events_clean
        && prove_msi_remapping(
            mapper,
            entries,
            &mut MsiStage {
                window,
                commands: &mut commands,
                device_table: &mut device_table,
                completion,
                completion_phys,
                device,
                edu_address,
                edu_command,
                edu_mmio,
                irt: irt_ptr.cast::<u32>().as_ptr(),
                irt_phys,
                blocking_irt,
                blocking_irt_phys,
            },
        );

    // ADR-0188: the I/O APIC's interrupts through its own table, with
    // the unit still enabled; its requester id goes back to IV=0.
    let ioapic_ok = msi_ok
        && ioapic_stage::prove_ioapic_remapping(
            mapper,
            entries,
            &mut ioapic_stage::IoApicStage {
                window,
                commands: &mut commands,
                device_table: &mut device_table,
                completion,
                completion_phys,
                segment: device.segment,
                route: ioapic_route,
                irt: ioapic_irt_ptr.cast::<u32>().as_ptr(),
                irt_phys: ioapic_irt_phys,
                blocking_irt,
                blocking_irt_phys,
            },
        );

    // ADR-0156: retire the domain, detach the EDU through the sealed
    // producer, and show the unit denies a write to the observer IOVA that
    // the tables still map and that was written moments ago. Only then
    // does the id return to the allocator.
    let id_released = ioapic_ok
        && match (ledger, &mut domain_ids, &bases) {
            (Ok((domain, _, _)), Ok(ids), Ok(verified)) => release_detached_domain_id(
                domain,
                ids,
                &owner,
                verified,
                window,
                &mut commands,
                completion_word,
                completion_phys,
                &mut device_table,
                &tables,
                device,
                target_phys,
                read_write,
                &target,
                edu_address,
                edu_command,
                edu_mmio,
            ),
            _ => false,
        };

    // Never turn translation off while the device may still master the bus:
    // force the EDU command register back first, and keep the unit enabled
    // and every frame pinned if that cannot be verified.
    let quiesced = pci::qemu_edu_config(edu_address)
        .is_ok_and(|current| current.command == edu_command)
        || (pci::qemu_edu_write_command(edu_address, edu_command)
            && pci::qemu_edu_config(edu_address)
                .is_ok_and(|current| current.command == edu_command));
    // Token dies at teardown even on the early-return path
    // below (frames then stay retained, fail-closed).
    revoke_amdvi_bases_verified(&mut owner);
    if !quiesced {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL bus_master_still_enabled iommu_left_enabled=1 frames_retained={PROBE_FRAME_COUNT}\n"
        ));
        return false;
    }
    let shutdown_base = match stop_unit(&mut owner, window, unit, original) {
        Ok(base) => base,
        Err(StopFailure::Restore) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL control_restore frames_retained={PROBE_FRAME_COUNT}\n"
            ));
            return false;
        }
        Err(StopFailure::Shutdown(error)) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL shutdown_verify={error:?} frames_retained={PROBE_FRAME_COUNT}\n"
            ));
            return false;
        }
    };
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED base={:#x} tokens_revoked=1 live_frames=0\n",
        shutdown_base,
    ));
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
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_FRAMES_OK released={PROBE_FRAME_COUNT} pmm_restored=1\n"
    ));
    if !id_released {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL enable={} published={} authorized={} hazard={} invalidated={} stale_denied={} events_clean={} msi={} released={}\n",
            u8::from(setup_ok),
            u8::from(published),
            u8::from(authorized),
            u8::from(hazard_observed),
            u8::from(invalidated),
            u8::from(stale_denied),
            u8::from(events_clean),
            u8::from(msi_ok),
            u8::from(id_released),
        ));
        return false;
    }

    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_REVOKE_OK dte_base={:#x} root={:#x} domain={} device={:04x}:{:02x}:{:02x}.{} revoked_iova={:#x} authorized_dma=1 stale_hazard_without_invalidation=1 invalidate_pages=1 completion_wait=1 stale_read_denied=1 stale_write_denied=1 event_log_clean=1 control_restored=1 bus_master=0\n",
        device_table_phys,
        l4_phys,
        DOMAIN_ID,
        device.segment,
        device.bus,
        device.device,
        device.function,
        REVOKED_IOVA,
    ));
    true
}

// ADR-0178: EDU MSI through AMD-Vi interrupt remapping. The vectors,
// handlers, counters and xAPIC/PIC helpers are shared with the VT-d
// stage (ADR-0124) in `qemu_lapic_msi`.
use crate::qemu_lapic_msi::{
    IR_LAPIC_EOI, IR_MSI_COUNT, IR_MSI_VECTOR, IR_SPURIOUS_COUNT, IR_SPURIOUS_VECTOR, LAPIC_EOI,
    LAPIC_IRR, LAPIC_ISR, LAPIC_SVR, LAPIC_SVR_ENABLE, LAPIC_TPR, PIC_MASTER_DATA,
    PIC_SLAVE_DATA, port_in, port_out,
};

#[path = "amdvi_ioapic_stage.rs"]
mod ioapic_stage;

/// Vacant slot after the EDU page for the temporary xAPIC mapping.
const MSI_LAPIC_SLOT: u64 = EDU_TEST_SLOT + PAGE_BYTES;
/// 2^8 legacy IRTEs (1 KiB) in one frame.
const IRT_LEN_FIELD: u8 = 8;
/// IRTE the remappable MSI selects. Its data value (0x62) differs from
/// the vector the entry delivers (0x61), so an MSI that bypassed the
/// table would latch 0x62 and is caught before interrupts are enabled.
const IRT_INDEX: u32 = 0x62;
const EDU_REG_IRQ_STATUS: usize = 0x24;
const EDU_REG_IRQ_RAISE: usize = 0x60;
const EDU_REG_IRQ_ACK: usize = 0x64;
const IR_POLLS: usize = 100_000;
const _: () = assert!(IRT_INDEX as u8 != IR_MSI_VECTOR);
const _: () = assert!(
    crate::amdvi_ir::amdvi_irt_bytes(IRT_LEN_FIELD) <= PAGE_BYTES
);

fn lapic_read(offset: usize) -> u32 {
    crate::qemu_lapic_msi::read(MSI_LAPIC_SLOT, offset)
}

fn lapic_write(offset: usize, value: u32) {
    crate::qemu_lapic_msi::write(MSI_LAPIC_SLOT, offset, value)
}

fn lapic_bank_empty(bank: usize) -> bool {
    crate::qemu_lapic_msi::bank_empty(MSI_LAPIC_SLOT, bank)
}

/// True when IRR holds exactly `vector` and nothing else.
fn lapic_irr_only(vector: u8) -> bool {
    (0..8).all(|bank| {
        let expected = if usize::from(vector / 32) == bank { 1 << (vector % 32) } else { 0 };
        lapic_read(LAPIC_IRR + bank * 0x10) == expected
    })
}

/// Everything the MSI stage needs from the DMA proof, borrowed.
struct MsiStage<'s, 'w, 'c, 'd> {
    window: &'s mut IommuMmioWindow<'w>,
    commands: &'s mut AmdViCommandBuffer<'c>,
    device_table: &'s mut AmdViDeviceTable<'d>,
    completion: *mut u64,
    completion_phys: u64,
    device: PciFunction,
    edu_address: pci::PciAddress,
    edu_command: u16,
    edu_mmio: *mut u8,
    irt: *mut u32,
    irt_phys: u64,
    blocking_irt: &'s [u32],
    blocking_irt_phys: u64,
}

struct MsiSaved {
    lapic_base: u64,
    svr: u32,
    pic_master: u8,
    pic_slave: u8,
    msi_cap: u8,
}

impl MsiStage<'_, '_, '_, '_> {
    fn write_irte(&self, value: u32) {
        // SAFETY: `irt` is the stage's PMM-owned, HHDM-mapped table
        // frame and IRT_INDEX lies inside 2^IRT_LEN_FIELD entries.
        unsafe { self.irt.add(IRT_INDEX as usize).write_volatile(value) };
        fence(Ordering::SeqCst);
    }

    fn read_irte(&self) -> u32 {
        // SAFETY: as in `write_irte`.
        unsafe { self.irt.add(IRT_INDEX as usize).read_volatile() }
    }

    /// Submit one command with a completion wait (ADR-0178: every
    /// table change is relied on only after its completion).
    fn submit(
        &mut self,
        name: &str,
        command: impl FnOnce(&mut AmdViCommandBuffer<'_>, u16) -> Result<u16, IommuError>,
    ) -> bool {
        submit_with_completion(
            self.window,
            self.commands,
            self.completion,
            self.completion_phys,
            COMPLETION_MARKER,
            name,
            command,
        )
    }

    fn invalidate_dte_and_irt(&mut self) -> bool {
        let device = self.device;
        self.submit("invalidate_device_table", |commands, head| {
            commands.invalidate_device_table_entry(device, head)
        }) && self.submit("invalidate_interrupt_table", |commands, head| {
            commands.invalidate_interrupt_table(device, head)
        })
    }

    fn bus_master(&self, on: bool) -> bool {
        let command = if on {
            self.edu_command | PCI_COMMAND_MEMORY | PCI_COMMAND_BUS_MASTER
        } else {
            self.edu_command
        };
        // `qemu_edu_write_command` reads the register back. The config
        // check (which refuses while bus mastering is on) is the extra
        // proof that it is off again.
        pci::qemu_edu_write_command(self.edu_address, command)
            && (on
                || pci::qemu_edu_config(self.edu_address)
                    .is_ok_and(|config| config.command == command))
    }

    fn ack_edu(&self) -> bool {
        edu_write32(self.edu_mmio, EDU_REG_IRQ_ACK, 1);
        edu_read32(self.edu_mmio, EDU_REG_IRQ_STATUS) == 0
    }

    /// Raise the EDU interrupt once. Expected delivered: it must
    /// latch alone at IR_MSI_VECTOR with IF clear, then be taken once
    /// and EOIed. Expected blocked: nothing latches, nothing is taken
    /// while IF is briefly set, and the count stays unchanged.
    fn raise(&self, delivered: bool) -> Result<(), &'static str> {
        let before = IR_MSI_COUNT.load(Ordering::SeqCst);
        edu_write32(self.edu_mmio, EDU_REG_IRQ_RAISE, 1);
        let latched = (0..IR_POLLS).any(|_| !lapic_bank_empty(LAPIC_IRR));
        if delivered {
            if !latched || !lapic_irr_only(IR_MSI_VECTOR) {
                let _ = self.ack_edu();
                return Err("msi_not_latched_alone");
            }
        } else if latched {
            let _ = self.ack_edu();
            return Err("blocked_msi_latched");
        }
        x86_64::instructions::interrupts::enable();
        for _ in 0..IR_POLLS {
            if IR_MSI_COUNT.load(Ordering::SeqCst) != before {
                break;
            }
            core::hint::spin_loop();
        }
        x86_64::instructions::interrupts::disable();
        let taken = IR_MSI_COUNT.load(Ordering::SeqCst) - before;
        let idle = lapic_bank_empty(LAPIC_IRR) && lapic_bank_empty(LAPIC_ISR);
        let acked = self.ack_edu();
        if taken != u32::from(delivered)
            || !idle
            || IR_SPURIOUS_COUNT.load(Ordering::SeqCst) != 0
            || !acked
        {
            return Err(if delivered { "msi_delivery" } else { "blocked_msi_delivered" });
        }
        Ok(())
    }

    fn body(&mut self, apic_id: u8, saved: &MsiSaved) -> Result<(), &'static str> {
        if lapic_read(LAPIC_TPR) != 0 {
            return Err("lapic_tpr_nonzero");
        }
        if !lapic_bank_empty(LAPIC_IRR) || !lapic_bank_empty(LAPIC_ISR) {
            return Err("lapic_irr_or_isr_busy");
        }
        port_out(PIC_MASTER_DATA, 0xff);
        port_out(PIC_SLAVE_DATA, 0xff);
        if port_in(PIC_MASTER_DATA) != 0xff || port_in(PIC_SLAVE_DATA) != 0xff {
            return Err("pic_mask");
        }
        IR_MSI_COUNT.store(0, Ordering::SeqCst);
        IR_SPURIOUS_COUNT.store(0, Ordering::SeqCst);
        IR_LAPIC_EOI.store(MSI_LAPIC_SLOT + LAPIC_EOI as u64, Ordering::SeqCst);
        lapic_write(LAPIC_SVR, (saved.svr & !0xff) | LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR));
        if lapic_read(LAPIC_SVR) & (LAPIC_SVR_ENABLE | 0xff)
            != LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR)
        {
            return Err("lapic_svr");
        }
        if !self.bus_master(true) {
            return Err("bus_master_on");
        }

        // Baseline (ADR-0179): the EDU's DTE carries the shared
        // blocking table, as every covered entry but the I/O APIC's
        // does. A compatibility-format MSI (data 0x61) selects IRTE
        // 0x61 of that table, which is invalid, so it is dropped where
        // IV=0 would have forwarded it untranslated (ADR-0178).
        if self.device_table.interrupt_table(self.device)
            != Some((self.blocking_irt_phys, AMDVI_IRT_MAX_LEN_FIELD))
        {
            return Err("dte_not_on_blocking_table");
        }
        let compat_address = match crate::amdvi_ir::compat_msi(IR_MSI_VECTOR, u32::from(apic_id)) {
            Ok((address, vector)) if vector == IR_MSI_VECTOR => address,
            _ => return Err("msi_compat_message"),
        };
        if !crate::qemu_edu_msi::set(self.edu_address, saved.msi_cap, true, compat_address, u16::from(IR_MSI_VECTOR)) {
            return Err("msi_program_compat");
        }
        self.raise(false)?;
        if !amdvi_blocking_irt_ok(self.blocking_irt) {
            return Err("blocking_table_changed");
        }
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_MSI_DEFAULT_BLOCKED iv=1 intctl=remap table={:#x} len_field={AMDVI_IRT_MAX_LEN_FIELD} msi_addr={compat_address:#x} msi_data={IR_MSI_VECTOR:#x} irte=0x0 irr=0 delivered=0\n",
            self.blocking_irt_phys,
        ));

        // Remapped: one valid IRTE, the table published in DTE word 2,
        // the DTE and the table invalidated with completion waits, and
        // a remappable MSI that names only the index.
        let irte = crate::amdvi_ir::amdvi_irte(IR_MSI_VECTOR, apic_id).map_err(|_| "irte_encode")?;
        let (msi_address, msi_data) =
            crate::amdvi_ir::amdvi_remappable_msi(IRT_INDEX, IRT_LEN_FIELD).map_err(|_| "msi_encode")?;
        if !crate::qemu_edu_msi::set(self.edu_address, saved.msi_cap, false, 0, 0) {
            return Err("msi_disable_compat");
        }
        self.write_irte(irte);
        // One store of word 2: the entry never passes through IV=0.
        self.device_table
            .replace_interrupt_table(self.device, self.blocking_irt_phys, self.irt_phys, IRT_LEN_FIELD)
            .map_err(|_| "dte_replace_interrupt_table")?;
        if self.device_table.interrupt_table(self.device) != Some((self.irt_phys, IRT_LEN_FIELD)) {
            return Err("dte_interrupt_table_readback");
        }
        if !self.invalidate_dte_and_irt() {
            return Err("invalidate_remap");
        }
        let msi_address = u32::try_from(msi_address).map_err(|_| "msi_address_width")?;
        if !crate::qemu_edu_msi::set(self.edu_address, saved.msi_cap, true, msi_address, msi_data as u16) {
            return Err("msi_program_remappable");
        }
        self.raise(true)?;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_MSI_REMAPPED iv=1 intctl=remap table={:#x} len_field={IRT_LEN_FIELD} index={IRT_INDEX:#x} irte={irte:#x} msi_addr={msi_address:#x} msi_data={msi_data:#x} vector={IR_MSI_VECTOR:#x} apic_id={apic_id} delivered=1 completion_wait=1\n",
            self.irt_phys,
        ));

        // Blocked: the same MSI after the IRTE is made invalid
        // (RemapEn=0) and the table invalidated with a completion wait.
        self.write_irte(crate::amdvi_ir::AMDVI_IRTE_BLOCKED);
        let device = self.device;
        if !self.submit("invalidate_interrupt_table", |commands, head| {
            commands.invalidate_interrupt_table(device, head)
        }) {
            return Err("invalidate_block");
        }
        self.raise(false)?;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_MSI_BLOCKED index={IRT_INDEX:#x} irte={:#x} completion_wait=1 irr=0 delivered=0 total_delivered={}\n",
            self.read_irte(),
            IR_MSI_COUNT.load(Ordering::SeqCst),
        ));
        Ok(())
    }

    /// Undo the stage: MSI and bus mastering off, the EDU's entry back
    /// on the blocking table (never through IV=0) with the DTE and both
    /// tables invalidated, its own IRTE zero.
    fn teardown(&mut self, msi_cap: u8) -> bool {
        let msi_off = crate::qemu_edu_msi::set(self.edu_address, msi_cap, false, 0, 0);
        let bme_off = self.bus_master(false);
        let blocking = (self.blocking_irt_phys, AMDVI_IRT_MAX_LEN_FIELD);
        let table = match self.device_table.interrupt_table(self.device) {
            Some(current) if current == blocking => true,
            Some((table, _)) => {
                self.device_table
                    .replace_interrupt_table(self.device, table, self.blocking_irt_phys, AMDVI_IRT_MAX_LEN_FIELD)
                    .is_ok()
                    && self.invalidate_dte_and_irt()
            }
            None => false,
        };
        self.write_irte(0);
        msi_off
            && bme_off
            && table
            && self.device_table.interrupt_table(self.device) == Some(blocking)
            && self.read_irte() == 0
            && amdvi_blocking_irt_ok(self.blocking_irt)
    }
}

/// ADR-0178 stage, run while the unit is enabled and the EDU's DTE
/// holds its translation: a baseline MSI dropped by the default
/// blocking table (ADR-0179), one MSI remapped through a valid IRTE of
/// the EDU's own table, and the same MSI blocked once that IRTE is
/// invalid. Restores MSI, bus mastering, the DTE word 2 (the blocking
/// table), the LAPIC SVR, the PIC masks and the LAPIC mapping on every
/// path.
fn prove_msi_remapping(
    mapper: &mut OffsetPageTable<'_>,
    entries: &[&Entry],
    stage: &mut MsiStage<'_, '_, '_, '_>,
) -> bool {
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL msi_interrupts_enabled");
        return false;
    }
    // Legacy 32-bit IRTEs are valid only while GA mode is off.
    if !matches!(stage.window.read64(AMDVI_REG_CONTROL),
        Ok(control) if control & crate::amdvi_ir::AMDVI_CONTROL_GA_ENABLE == 0)
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL msi_ga_mode");
        return false;
    }
    let Some((apic_id, lapic_base)) = crate::lapic_probe::current_bsp_xapic() else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL msi_no_bsp_xapic");
        return false;
    };
    if !crate::lapic_mmio::safe_mmio_region(lapic_base, entries) {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL msi_lapic_overlaps_ram");
        return false;
    }
    let msi_cap = match crate::qemu_edu_msi::capability(stage.edu_address) {
        Ok(cap) => cap,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL msi_cap={error}\n"));
            return false;
        }
    };
    if !crate::qemu_lapic_msi::map(mapper, MSI_LAPIC_SLOT, lapic_base, &mut PmmFrames) {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL msi_lapic_map");
        return false;
    }
    let saved = MsiSaved {
        lapic_base,
        svr: lapic_read(LAPIC_SVR),
        pic_master: port_in(PIC_MASTER_DATA),
        pic_slave: port_in(PIC_SLAVE_DATA),
        msi_cap,
    };
    let result = stage.body(apic_id as u8, &saved);
    let torn_down = stage.teardown(saved.msi_cap);
    lapic_write(LAPIC_SVR, saved.svr);
    let svr_restored = lapic_read(LAPIC_SVR);
    let lapic_idle = lapic_bank_empty(LAPIC_IRR) && lapic_bank_empty(LAPIC_ISR);
    IR_LAPIC_EOI.store(0, Ordering::SeqCst);
    port_out(PIC_MASTER_DATA, saved.pic_master);
    port_out(PIC_SLAVE_DATA, saved.pic_slave);
    let pic = port_in(PIC_MASTER_DATA) == saved.pic_master && port_in(PIC_SLAVE_DATA) == saved.pic_slave;
    let unmapped = crate::qemu_lapic_msi::unmap(mapper, MSI_LAPIC_SLOT, saved.lapic_base);
    let audit = stage.device_table.interrupt_audit(stage.blocking_irt_phys);
    let restored = torn_down && svr_restored == saved.svr && lapic_idle && pic && unmapped;
    match (result, audit) {
        (Ok(()), Some(audit)) if restored && audit.own == 0 => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_MSI_RESTORED msi=0 bme=0 dte_interrupt_table=blocking irte=0 audit_blocking={} audit_own=0 audit_untranslated={} svr_saved={:#x} svr_restored={svr_restored:#x} pic_restored=1 lapic_unmapped=1\n",
                audit.blocking, audit.untranslated, saved.svr,
            ));
            true
        }
        (Ok(()), audit) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL msi_restore audit={audit:?}\n"
            ));
            false
        }
        (Err(error), _) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL msi={error} restored={}\n",
                u8::from(restored)
            ));
            false
        }
    }
}

fn aperture_is_not_ram(base: u64, length: u64, entries: &[&Entry]) -> bool {
    let Some(end) = base.checked_add(length) else {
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
    endpoint: TranslatedEndpoint,
    ivrs_specials: Option<IvrsSpecialDevices>,
    madt: Option<&crate::acpi_tables::MadtSummary>,
) -> bool {
    // ADR-0152: the DMA ledger is bound to the IVRS-resolved endpoint,
    // which must be the EDU function on this unit.
    if endpoint.segment() != segment
        || endpoint.unit_base() != register_base
        || (endpoint.bus(), endpoint.device(), endpoint.function())
            != (edu_address.bus, edu_address.device, edu_address.function)
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL endpoint_mismatch");
        return false;
    }
    if segment != 0
        || register_base == 0
        || register_base & (PAGE_BYTES - 1) != 0
        || !aperture_is_not_ram(register_base, REGISTER_BYTES as u64, entries)
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_unit_aperture");
        return false;
    }
    // ADR-0179: the I/O APIC requester ids this unit's IVRS names stay
    // off the blocking interrupt table (I/O APIC remapping comes later);
    // without one, the boot I/O APIC's interrupts would be dropped.
    let (ioapic_ids, ioapic_count) = ioapic_requesters(&ivrs_specials, segment, register_base);
    if ioapic_count == 0 {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL no_ivrs_ioapic_source");
        return false;
    }
    // ADR-0188: where COM1's ISA IRQ arrives, before the unit is touched.
    let ioapic_route = match ivrs_specials.as_ref().map(|specials| {
        ioapic_stage::IoApicRoute::resolve(
            madt,
            specials,
            segment,
            register_base,
            &ioapic_ids[..ioapic_count],
        )
    }) {
        Some(Ok(route)) if aperture_is_not_ram(route.base & !(PAGE_BYTES - 1), PAGE_BYTES, entries) => route,
        Some(Ok(_)) => {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_route=ram");
            return false;
        }
        Some(Err(error)) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_AMDVI_FAIL ioapic_route={error}\n"));
            return false;
        }
        None => {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_route=no_ivrs");
            return false;
        }
    };
    if x86_64::instructions::interrupts::are_enabled() || !pat_uc_mapping_supported() {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL unsafe_mmio_mapping_state");
        return false;
    }
    let edu = match pci::qemu_edu_config(edu_address) {
        Ok(edu) if aperture_is_not_ram(edu.bar0, PAGE_BYTES, entries) => edu,
        _ => {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL edu_config");
            return false;
        }
    };

    // SAFETY: `hhdm` is Limine's offset. Boot is still BSP-only and the
    // tables are changed only by this CPU; interrupts stay disabled except
    // for short interrupt windows, whose handlers count and EOI and touch no
    // page table. Nothing this
    // function calls while the mapper lives builds another one: helpers that
    // map take this mapper, and PCI configuration uses port I/O.
    let mut mapper = match unsafe { crate::paging::live_mapper_checked(hhdm) } {
        Ok(mapper) => mapper,
        Err(crate::paging::LiveMapperError::Root) => {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_cr3_mapping");
            return false;
        }
        Err(crate::paging::LiveMapperError::Offset) => {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_hhdm");
            return false;
        }
    };
    let Some(hhdm_register_va) = hhdm
        .checked_add(register_base)
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_register_address");
        return false;
    };
    let Some(hhdm_edu_va) = hhdm
        .checked_add(edu.bar0)
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL invalid_edu_address");
        return false;
    };

    if mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
        || mapper
            .translate_addr(VirtAddr::new(TEST_SLOT + REGISTER_BYTES as u64 - 1))
            .is_some()
        || mapper.translate_addr(hhdm_register_va).is_some()
        || mapper
            .translate_addr(VirtAddr::new(EDU_TEST_SLOT))
            .is_some()
        || mapper.translate_addr(hhdm_edu_va).is_some()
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

    let edu_page = Page::<Size4KiB>::containing_address(VirtAddr::new(EDU_TEST_SLOT));
    let edu_frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(edu.bar0));
    // SAFETY: the vacant slot after the register window maps the validated
    // EDU register page, which is not RAM and has no HHDM alias.
    let edu_mapped = match unsafe { mapper.map_to(edu_page, edu_frame, flags, &mut PmmFrames) } {
        Ok(flush) => {
            flush.flush();
            true
        }
        Err(_) => false,
    };
    if !edu_mapped {
        let rollback_ok =
            unmap_register_window(&mut mapper, TEST_SLOT, register_base, mapped_pages);
        serial::write_line(if rollback_ok {
            "WOLFOS_QEMU_AMDVI_FAIL edu_map"
        } else {
            "WOLFOS_QEMU_AMDVI_FAIL edu_map_rollback"
        });
        return false;
    }

    let mut probe_ok = false;
    let base = NonNull::new(TEST_SLOT as *mut u8);
    if let Some(base) = base {
        // SAFETY: the live pages form the exact reserved UC/NX aperture,
        // exclusive during this BSP-only probe; accesses stay within it.
        match unsafe { IommuMmioWindow::from_mapped(base, register_base, REGISTER_BYTES) } {
            Ok(mut window) => {
                if let Some(registers) = UnitRegisters::read(&mut window) {
                    serial::write_fmt(format_args!(
                        "WOLFOS_QEMU_AMDVI_REGS base={:#x} iommu_device_id={:#x} dte_base={:#x} command_base={:#x} control={:#x} efr={:#x} head={:#x} tail={:#x} status={:#x}\n",
                        register_base,
                        iommu_device_id,
                        registers.snapshot.device_table,
                        registers.snapshot.command_buffer,
                        registers.snapshot.control,
                        registers.extended_features,
                        registers.command_head,
                        registers.command_tail,
                        registers.status,
                    ));
                    let device = PciFunction {
                        segment,
                        bus: edu_address.bus,
                        device: edu_address.device,
                        function: edu_address.function,
                    };
                    let pci_device_safe = pci::qemu_edu_config(edu_address).is_ok_and(|current| {
                        current.command == edu.command && current.bar0 == edu.bar0
                    });
                    probe_ok = registers.idle()
                        && pci_device_safe
                        && prove_dma_revocation(
                            hhdm,
                            &mut mapper,
                            entries,
                            device,
                            endpoint,
                            edu_address,
                            edu.command,
                            EDU_TEST_SLOT as *mut u8,
                            &mut window,
                            registers.snapshot,
                            &ioapic_ids[..ioapic_count],
                            ioapic_route,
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

    let edu_unmapped = match mapper.unmap(edu_page) {
        Ok((frame, flush)) => {
            flush.flush();
            frame == edu_frame
        }
        Err(_) => false,
    };
    let rollback_ok = unmap_register_window(&mut mapper, TEST_SLOT, register_base, mapped_pages);
    if !rollback_ok
        || !edu_unmapped
        || mapper
            .translate_addr(VirtAddr::new(EDU_TEST_SLOT))
            .is_some()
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
        "WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 authorized_dma=1 revoked_dma_denied=1 event_log_clean=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 event_log_enabled=0 bus_master=0",
    );
    true
}
