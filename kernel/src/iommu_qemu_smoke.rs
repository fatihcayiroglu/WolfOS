//! Isolated QEMU-only Intel VT-d hardware probe.
//!
//! This proves ACPI discovery, real emulated capability reads,
//! root/context/invalidation programming, and one denied QEMU EDU DMA request.
//! Only the feature-gated EDU device gets bus mastering, after translation is
//! active; both are disabled again before the proof is reported.

use core::arch::asm;
use core::ptr::NonNull;
use core::sync::atomic::Ordering;
use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_FRAMEBUFFER, MEMMAP_USABLE,
};
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTableFlags, PhysFrame,
    Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::dma_protection::{
    DetachTarget, DmaAccess, IommuFamily, RetiredDomainId, DmaDomain, DmaError, DmaPermissions as PolicyPermissions,
    InvalidationCompletion, DomainIdAllocator, DomainIdLease, InvalidationRequest, PciDevice, RevokedDmaRange,
};
use crate::iommu_backend::{
    DeclaredUnit, DmaPageTables, DmaPermissions, DmaTableFormat, VtdContextCacheGranularity, IommuError, IommuMmioWindow, IommuTablePage,
    PciFunction, PinnedTableFrames, TableFrameOracle, VtdCapabilities, VtdContextTable, VtdRootTable,
    VtdRootTableVerified, LoggedDmaFault, VtdFaultDrain, drain_vtd_dma_faults,
    VtdIrEnabled, VtdIrFrames, VtdIrPlatform, VtdUnitOwner, VTD_IR_TABLE_ENTRIES, claim_vtd_unit,
    install_vtd_irte, remove_vtd_irte,
    disable_vtd_interrupt_remapping, enable_vtd_interrupt_remapping,
    detach_vtd_domain, enable_vtd_unit_os_after_root_verified, flush_vtd_domain_iotlb,
    publish_and_verify_vtd_root_table, VtdDmaDrain, VtdDomainDetached, VtdIotlbGranularity,
    recheck_vtd_ir_enabled, verify_vtd_unit_shutdown, IommuUnitRegisters, VTD_REG_CAP,
    attach_vtd_domain_queued, detach_vtd_domain_queued, disable_vtd_translation_under_ir,
    enable_vtd_translation_under_ir, flush_vtd_domain_iotlb_queued,
    VTD_REG_ECAP, VTD_REG_FSTS, VTD_REG_GCMD, VTD_REG_GSTS, VTD_REG_VERSION,
};
use crate::vtd_ir::{VTD_GSTS_IRES, VTD_GSTS_IRTPS, VTD_GSTS_QIES, VTD_REG_IQH, vtd_remapped_msi};
use crate::acpi_tables::TranslatedEndpoint;
use crate::{pci, pmm, serial};

#[path = "vtd_ioapic_stage.rs"]
mod vtd_ioapic_stage;
use vtd_ioapic_stage::VtdIoApicRoute;

const TEST_SLOT: u64 = 0x0000_4000_0000_6000;
const EDU_TEST_SLOT: u64 = TEST_SLOT + PAGE_BYTES;
const PAGE_BYTES: u64 = 4096;
const GCMD_TRANSLATION_ENABLE: u32 = 1 << 31;
const GSTS_ROOT_TABLE_POINTER_STATUS: u32 = 1 << 30;
const TEST_DOMAIN: u16 = 1;
const TEST_MAPPING_IOVA: u64 = 0x2000;
const TEST_COPY_OFFSET: usize = 64;
const TEST_PAYLOAD: [u8; 16] = *b"WolfOS DMA proof";
const _: () = assert!(
    TEST_PAYLOAD.len() <= TEST_COPY_OFFSET
        && TEST_COPY_OFFSET + TEST_PAYLOAD.len() <= PAGE_BYTES as usize
);
const MAX_REGISTER_POLLS: usize = 1_000_000;
const MAX_EDU_DMA_POLLS: usize = 100_000_000;
const EDU_DMA_SOURCE: u64 = 0x1000;
const EDU_DMA_BUFFER: u64 = 0x40000;
const EDU_DMA_BYTES: u64 = 16;
const EDU_REG_DMA_SOURCE: usize = 0x80;
const EDU_REG_DMA_DESTINATION: usize = 0x88;
const EDU_REG_DMA_COUNT: usize = 0x90;
const EDU_REG_DMA_COMMAND: usize = 0x98;
const EDU_DMA_RUN: u32 = 1;
const EDU_DMA_TO_RAM: u32 = 1 << 1;
const VT_D_FSTS_PPF: u32 = 1 << 1;
const VT_D_FSTS_PFO: u32 = 1;
const VT_D_FRCD_PRESENT: u64 = 1 << 63;
const VT_D_FRCD_TYPE: u64 = 1 << 62;
const VT_D_FRCD_REASON_SHIFT: u32 = 32;
const VT_D_FRCD_REASON_READ_PERMISSION: u8 = 6;
/// Fault reason 2: the context entry used for the request is not present
/// (QEMU 8.2.2 `VTD_FR_CONTEXT_ENTRY_P`; read from the fault record only).
const VT_D_FRCD_REASON_CONTEXT_NOT_PRESENT: u8 = 2;
const VT_D_FRCD_ADDRESS_MASK: u64 = !0xfff;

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

fn frames_identified(
    hhdm: u64,
    root_table: &VtdRootTable<'_>,
    context_table: &VtdContextTable<'_>,
    tables: &DmaPageTables<'_>,
    root: u64,
    context: u64,
    table_pages: usize,
) -> Result<(), IommuError> {
    let frames = pmm::KernelFrames;
    if !root_table.frames_identified(&frames)
        || !context_table.frames_identified(&frames)
        || !tables.frames_identified(&frames)
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL frames_identified");
        return Err(IommuError::CorruptTable);
    }
    // The root page object presented as the context's frame.
    let root_virtual = hhdm.checked_add(root).ok_or(IommuError::InvalidPage)?;
    let wrong_frame_refused = !frames.backs(root_virtual, context);
    // A frame the PMM no longer holds.
    let freed = allocate_test_table_page(hhdm)?.physical;
    pmm::free_frame(freed).map_err(|_| IommuError::InvalidPage)?;
    let freed_virtual = hhdm.checked_add(freed).ok_or(IommuError::InvalidPage)?;
    let freed_refused = !frames.backs(freed_virtual, freed);
    if !wrong_frame_refused || !freed_refused {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL frames_negative");
        return Err(IommuError::CorruptTable);
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_FRAMES_IDENTIFIED root={root:#x} context={context:#x} table_pages={table_pages} source=pmm wrong_frame=refused freed=refused\n",
    ));
    Ok(())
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
    Policy(DmaError),
    Timeout,
    Device,
}

fn edu_read32(base: *mut u8, offset: usize) -> u32 {
    // SAFETY: caller provides a mapped UC page and keeps offset within BAR0.
    u32::from_le(unsafe { base.add(offset).cast::<u32>().read_volatile() })
}

fn edu_write32(base: *mut u8, offset: usize, value: u32) {
    // SAFETY: caller provides a mapped UC page and keeps offset within BAR0.
    unsafe { base.add(offset).cast::<u32>().write_volatile(value.to_le()) };
}

fn edu_write64(base: *mut u8, offset: usize, value: u64) {
    // SAFETY: caller provides a mapped UC page and keeps offset within BAR0.
    unsafe { base.add(offset).cast::<u64>().write_volatile(value.to_le()) };
}

impl From<IommuError> for SetupError {
    fn from(error: IommuError) -> Self {
        Self::Register(error)
    }
}

impl From<DmaError> for SetupError {
    fn from(error: DmaError) -> Self {
        Self::Policy(error)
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

fn recover_edu_dma_controls(
    address: pci::PciAddress,
    config: pci::QemuEduConfig,
    window: &mut IommuMmioWindow<'_>,
    bus_master_may_be_enabled: bool,
    translation_may_be_enabled: bool,
) -> bool {
    let bus_master_disabled = !bus_master_may_be_enabled
        || pci::qemu_edu_write_command(address, config.command);
    if !bus_master_disabled {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL recovery_bus_master_disable");
        return false;
    }

    let translation_disabled = if translation_may_be_enabled {
        window.write32(VTD_REG_GCMD, 0).is_ok()
            && wait_register32(
                window,
                VTD_REG_GSTS,
                GCMD_TRANSLATION_ENABLE,
                false,
                MAX_REGISTER_POLLS,
            )
            .is_ok()
    } else {
        true
    };
    if !translation_disabled {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL recovery_translation_disable");
        return false;
    }

    let restored = matches!(
        (window.read32(VTD_REG_GSTS), pci::qemu_edu_config(address)),
        (Ok(status), Ok(restored))
            if status & GCMD_TRANSLATION_ENABLE == 0
                && restored.command == config.command
    );
    if !restored {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL recovery_state_verification");
    }
    restored
}

/// Apply one ledger request to the page tables, run the caller's extra
/// programming, then prove the invalidation through the sealed backend
/// producer. The flush consumes the tables' proof that the change is
/// already in place (ADR-0153), and the policy ledger accepts the
/// completion only with that producer's evidence for this exact request
/// (ADR-0140); any failure, before or after the flush write, records the
/// request failed.
fn complete_test_invalidation<'w>(
    domain: &mut DmaDomain<1>,
    request: InvalidationRequest,
    tables: &mut DmaPageTables<'_>,
    paths: (&VtdRootTable<'_>, &VtdContextTable<'_>),
    window: &mut IommuMmioWindow<'w>,
    owner: &mut VtdUnitOwner,
    root: VtdRootTableVerified,
    program: impl FnOnce(
        &DmaPageTables<'_>,
        &mut IommuMmioWindow<'w>,
        &mut VtdUnitOwner,
    ) -> Result<(), SetupError>,
) -> Result<(InvalidationCompletion, VtdIotlbGranularity, VtdDmaDrain), SetupError> {
    let flushed = tables.apply(request).map_err(SetupError::from).and_then(|applied| {
        program(tables, window, owner)?;
        flush_vtd_domain_iotlb(owner, &root, window, paths.0, paths.1, applied, MAX_REGISTER_POLLS)
            .map_err(SetupError::from)
    });
    match flushed {
        Ok(evidence) => {
            let granularity = evidence.granularity();
            let drain = evidence.drain();
            Ok((domain.record_invalidation_complete(evidence)?, granularity, drain))
        }
        Err(error) => {
            domain.record_invalidation_failed(request)?;
            Err(error)
        }
    }
}

/// ADR-0155: which pending DMA the unit drained with the flush.
const fn drain_name(drain: VtdDmaDrain) -> &'static str {
    match (drain.reads, drain.writes) {
        (true, true) => "rw",
        (true, false) => "r",
        (false, true) => "w",
        (false, false) => "none",
    }
}

/// ADR-0173: the context-cache granularity a detach covered.
const fn context_cache_name(granularity: VtdContextCacheGranularity) -> &'static str {
    match granularity {
        VtdContextCacheGranularity::Device => "device",
        VtdContextCacheGranularity::Domain => "domain",
        VtdContextCacheGranularity::Global => "global",
    }
}

const fn granularity_name(granularity: VtdIotlbGranularity) -> &'static str {
    match granularity {
        VtdIotlbGranularity::Domain => "domain",
        VtdIotlbGranularity::Global => "global",
    }
}

fn transfer_test_payload(
    edu_mmio: *mut u8,
    source: u64,
    destination: u64,
    command: u32,
) -> Result<(), SetupError> {
    if edu_read32(edu_mmio, EDU_REG_DMA_COMMAND) & EDU_DMA_RUN != 0 {
        return Err(SetupError::Device);
    }
    edu_write64(edu_mmio, EDU_REG_DMA_SOURCE, source);
    edu_write64(edu_mmio, EDU_REG_DMA_DESTINATION, destination);
    edu_write64(edu_mmio, EDU_REG_DMA_COUNT, TEST_PAYLOAD.len() as u64);
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    edu_write32(edu_mmio, EDU_REG_DMA_COMMAND, EDU_DMA_RUN | command);
    for _ in 0..MAX_EDU_DMA_POLLS {
        if edu_read32(edu_mmio, EDU_REG_DMA_COMMAND) & EDU_DMA_RUN == 0 {
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(SetupError::Timeout)
}

/// ADR-0156 runtime stage: with translation enabled, detach the retired
/// domain's device through the sealed producer, then have the EDU read the
/// IOVA it was once allowed to read. The unit must record a
/// context-not-present fault for the EDU at that IOVA: a cached copy of
/// the old context entry would instead give a read-permission fault from
/// the revoked tables. The fault is cleared, bus mastering and translation
/// are switched off, and the evidence is returned for the allocator.
#[allow(clippy::too_many_arguments)]
fn prove_domain_detach(
    address: pci::PciAddress,
    config: pci::QemuEduConfig,
    edu_mmio: *mut u8,
    device: PciFunction,
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    owner: &mut VtdUnitOwner,
    root: VtdRootTableVerified,
    root_table: &VtdRootTable<'_>,
    context_table: &mut VtdContextTable<'_>,
    target: DetachTarget,
    second_level_root: u64,
) -> Result<VtdDomainDetached, SetupError> {
    let mut translation_may_be_enabled = false;
    let mut bus_master_may_be_enabled = false;
    let attempt = (|| -> Result<(VtdDomainDetached, u32, u64, u8), SetupError> {
        if window.read32(VTD_REG_FSTS)? & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0 {
            return Err(SetupError::Device);
        }
        translation_may_be_enabled = true;
        enable_vtd_unit_os_after_root_verified(owner, window, unit, MAX_REGISTER_POLLS, root)?;
        let detached = detach_vtd_domain(
            owner, &root, window, root_table, context_table, target, second_level_root,
            MAX_REGISTER_POLLS,
        )?;
        if !context_table.is_absent(device) {
            return Err(SetupError::Register(IommuError::CorruptTable));
        }
        bus_master_may_be_enabled = true;
        if !pci::qemu_edu_write_command(address, config.command | (1 << 1) | (1 << 2)) {
            return Err(SetupError::Device);
        }
        transfer_test_payload(edu_mmio, TEST_MAPPING_IOVA, EDU_DMA_BUFFER, 0)?;
        if !pci::qemu_edu_write_command(address, config.command) {
            return Err(SetupError::Device);
        }
        bus_master_may_be_enabled = false;
        let fsts = window.read32(VTD_REG_FSTS)?;
        let fault_address = window.read64(0x220)?;
        let record = window.read64(0x228)?;
        let expected_sid = (u16::from(device.bus) << 8)
            | (u16::from(device.device) << 3)
            | u16::from(device.function);
        let reason = ((record >> VT_D_FRCD_REASON_SHIFT) & 0xff) as u8;
        if fsts & VT_D_FSTS_PPF == 0
            || fsts & VT_D_FSTS_PFO != 0
            || record & VT_D_FRCD_PRESENT == 0
            || record as u16 != expected_sid
            || fault_address & VT_D_FRCD_ADDRESS_MASK != TEST_MAPPING_IOVA
            || reason != VT_D_FRCD_REASON_CONTEXT_NOT_PRESENT
        {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL detach_fault fsts={fsts:#x} fault_addr={fault_address:#x} frcd={record:#x} reason={reason:#x}\n"
            ));
            return Err(SetupError::Device);
        }
        Ok((detached, fsts, fault_address, reason))
    })();
    let restored = recover_edu_dma_controls(
        address, config, window, bus_master_may_be_enabled, translation_may_be_enabled,
    );
    let (detached, fsts, fault_address, reason) = attempt?;
    if !restored {
        return Err(SetupError::Device);
    }
    window.write64(0x228, VT_D_FRCD_PRESENT)?;
    if window.read32(VTD_REG_FSTS)? & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0
        || window.read64(0x228)? & VT_D_FRCD_PRESENT != 0
    {
        return Err(SetupError::Device);
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_DOMAIN_DETACHED domain={} unit={:#x} context_cleared=1 context_cache={} iotlb={} sealed=1 fsts={:#x} fault_addr={:#x} reason={:#x} context_not_present=1 fault_cleared=1 bme=0 te=0\n",
        target.domain_id(),
        unit.register_base,
        context_cache_name(detached.context_cache()),
        granularity_name(detached.granularity()),
        fsts,
        fault_address & VT_D_FRCD_ADDRESS_MASK,
        reason,
    ));
    Ok(detached)
}

/// ADR-0142/0156: the retired test domain's id goes back to its
/// allocator only with the sealed detach evidence for that retirement,
/// and is then the id leased again.
#[allow(clippy::too_many_arguments)]
fn release_detached_domain_id(
    address: pci::PciAddress,
    config: pci::QemuEduConfig,
    edu_mmio: *mut u8,
    device: PciFunction,
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    owner: &mut VtdUnitOwner,
    root: VtdRootTableVerified,
    root_table: &VtdRootTable<'_>,
    context_table: &mut VtdContextTable<'_>,
    second_level_root: u64,
    retired: RetiredDomainId,
    domain_ids: &mut DomainIdAllocator<1>,
    second_level: PinnedTableFrames<4>,
) -> Option<DomainIdLease> {
    let retired_id = retired.domain_id();
    let released = prove_domain_detach(
        address, config, edu_mmio, device, window, unit, owner, root, root_table, context_table,
        retired.detach_target(), second_level_root,
    )
    .and_then(|detached| Ok(domain_ids.release(retired, detached)?))
    .and_then(|receipt| {
        // ADR-0172: only now can the IOMMU no longer reach the
        // second-level frames, so only this receipt frees them.
        let freed = second_level
            .release(&mut pmm::KernelFrames, &receipt)
            .map_err(|_| SetupError::Device)?;
        Ok((domain_ids.allocate()?, freed))
    });
    match released {
        Ok((reused, freed))
            if retired_id == TEST_DOMAIN && reused.domain_id() == TEST_DOMAIN && freed == 4 =>
        {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_DOMAIN_RETIRED domain={} unit={:#x} outstanding=0 released=1 released_only_after_revoke=1 released_only_after_detach=1 table_frames_released={}\n",
                retired_id,
                unit.register_base,
                freed,
            ));
            Some(reused)
        }
        other => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL domain_release={:?}\n",
                other.map(|(lease, freed)| (lease.domain_id(), freed)).err()
            ));
            None
        }
    }
}

fn verify_mapping_revocation(
    hhdm: u64,
    mut domain: DmaDomain<1>,
    mut domain_ids: DomainIdAllocator<1>,
    device: PciFunction,
    address: pci::PciAddress,
    config: pci::QemuEduConfig,
    edu_mmio: *mut u8,
    tables: &mut DmaPageTables<'_>,
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    owner: &mut VtdUnitOwner,
    root: VtdRootTableVerified,
    root_table: &VtdRootTable<'_>,
    context_table: &VtdContextTable<'_>,
) -> Result<(RetiredDomainId, DomainIdAllocator<1>), SetupError> {
    if !pci::qemu_edu_config(address).is_ok_and(|current| current.command == config.command) {
        return Err(SetupError::Device);
    }
    let target = allocate_test_table_page(hhdm)?;
    let bytes = target.virtual_page.cast::<u8>().as_ptr();
    // SAFETY: this exclusive PMM frame is still unexposed. Both the input
    // and output are bounded, disjoint portions of the same pinned page.
    for (index, value) in TEST_PAYLOAD.iter().copied().enumerate() {
        unsafe { bytes.add(index).write_volatile(value) };
    }
    let policy_device = PciDevice {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    };
    let policy_permissions = PolicyPermissions {
        device_read: true,
        device_write: true,
    };
    let pte_permissions = DmaPermissions {
        device_read: true,
        device_write: true,
    };
    let mut bus_master_may_be_enabled = false;
    let result = (|| -> Result<RevokedDmaRange, SetupError> {
        let (lease, publish) = domain.map(
            TEST_MAPPING_IOVA,
            target.physical,
            PAGE_BYTES,
            policy_permissions,
        )?;
        let (_, publish_granularity, publish_drain) = complete_test_invalidation(
            &mut domain, publish, tables, (root_table, context_table), window, owner, root, |tables, window, owner| {
            // Audit readback before translation is enabled: the walk
            // must end at exactly the leaf the applied publish wrote.
            if !tables.contains_mapping(device, TEST_MAPPING_IOVA, target.physical, pte_permissions)
            {
                return Err(SetupError::Register(IommuError::CorruptTable));
            }
            // Runtime enable through the owner-gated producer: the
            // sealed root-table token is re-checked live (owner,
            // generation, RTADDR readback, GSTS = RTPS only) right
            // before the GCMD TE write, then the two-read TE poll.
            enable_vtd_unit_os_after_root_verified(
                owner,
                window,
                unit,
                MAX_REGISTER_POLLS,
                root,
            )?;
            Ok(())
        })?;
        let copy_iova = TEST_MAPPING_IOVA + TEST_COPY_OFFSET as u64;
        let transfer_bytes = TEST_PAYLOAD.len() as u64;
        let read_allowed = domain.permits_access(
            policy_device, TEST_MAPPING_IOVA, transfer_bytes, DmaAccess::DeviceRead,
        );
        let write_allowed = domain.permits_access(
            policy_device, copy_iova, transfer_bytes, DmaAccess::DeviceWrite,
        );
        if !read_allowed || !write_allowed {
            return Err(SetupError::Device);
        }
        bus_master_may_be_enabled = true;
        if !pci::qemu_edu_write_command(address, config.command | (1 << 1) | (1 << 2)) {
            return Err(SetupError::Device);
        }
        transfer_test_payload(edu_mmio, TEST_MAPPING_IOVA, EDU_DMA_BUFFER, 0)?;
        transfer_test_payload(edu_mmio, EDU_DMA_BUFFER, copy_iova, EDU_DMA_TO_RAM)?;
        if !pci::qemu_edu_write_command(address, config.command)
            || !pci::qemu_edu_config(address).is_ok_and(|current| current.command == config.command)
        {
            return Err(SetupError::Device);
        }
        bus_master_may_be_enabled = false;
        // SAFETY: the transfer completed and bus mastering is disabled. The
        // pinned page remains exclusively owned and the output stays in bounds.
        let copy_verified = TEST_PAYLOAD.iter().copied().enumerate().all(|(index, value)| unsafe {
            bytes.add(index).read_volatile() == value
                && bytes.add(TEST_COPY_OFFSET + index).read_volatile() == value
        });
        if !copy_verified || window.read32(VTD_REG_FSTS)? & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0 {
            return Err(SetupError::Device);
        }

        let revoke = domain.unmap(lease)?;
        let (InvalidationCompletion::Revoked(released), revoke_granularity, revoke_drain) = complete_test_invalidation(
            &mut domain, revoke, tables, (root_table, context_table), window, owner, root, |tables, _, _| {
            // The applied revoke cleared exactly this leaf.
            if tables.contains_mapping(device, TEST_MAPPING_IOVA, target.physical, pte_permissions) {
                return Err(SetupError::Register(IommuError::CorruptTable));
            }
            Ok(())
        })? else {
            return Err(SetupError::Device);
        };
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE domain={} unit={:#x} publish={} revoke={} sealed=1 caller_asserted=0 publish_drain={} revoke_drain={}\n",
            TEST_DOMAIN,
            unit.register_base,
            granularity_name(publish_granularity),
            granularity_name(revoke_granularity),
            drain_name(publish_drain),
            drain_name(revoke_drain),
        ));
        if domain.permits_access(policy_device, TEST_MAPPING_IOVA, PAGE_BYTES, DmaAccess::DeviceRead) {
            return Err(SetupError::Device);
        }

        // Hardware stale-translation rejection: translation stays enabled
        // and the exact previously authorized EDU transfer pair is retried
        // after the mapping revocation. Both the stale read and the stale
        // write must be rejected by the IOMMU itself, not merely by the
        // kernel policy ledger. Both the source and copy regions are
        // inverted first: a surviving stale read would load the inverted
        // source into the EDU buffer, and a surviving stale write would
        // replace the inverted copy region with the retained buffer bytes.
        // Either change is detectable, and the fault-record checks below
        // independently require a denied stale READ at the revoked IOVA.
        let inverted: [u8; TEST_PAYLOAD.len()] = core::array::from_fn(|index| !TEST_PAYLOAD[index]);
        for (index, value) in inverted.iter().copied().enumerate() {
            // SAFETY: the pinned page is still exclusively owned and both
            // inverted patterns stay within the original payload bounds.
            unsafe {
                bytes.add(index).write_volatile(value);
                bytes.add(TEST_COPY_OFFSET + index).write_volatile(value);
            }
        }
        bus_master_may_be_enabled = true;
        if !pci::qemu_edu_write_command(address, config.command | (1 << 1) | (1 << 2)) {
            return Err(SetupError::Device);
        }
        transfer_test_payload(edu_mmio, TEST_MAPPING_IOVA, EDU_DMA_BUFFER, 0)?;
        transfer_test_payload(edu_mmio, EDU_DMA_BUFFER, copy_iova, EDU_DMA_TO_RAM)?;
        if !pci::qemu_edu_write_command(address, config.command)
            || !pci::qemu_edu_config(address).is_ok_and(|current| current.command == config.command)
        {
            return Err(SetupError::Device);
        }
        bus_master_may_be_enabled = false;

        let stale_fsts = window.read32(VTD_REG_FSTS)?;
        let stale_fault_address = window.read64(0x220)?;
        let stale_record = window.read64(0x228)?;
        let stale_sid = stale_record as u16;
        let expected_sid = (u16::from(device.bus) << 8)
            | (u16::from(device.device) << 3)
            | u16::from(device.function);
        let stale_reason = ((stale_record >> VT_D_FRCD_REASON_SHIFT) & 0xff) as u8;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_STALE_FAULT fsts={:#x} fault_addr={:#x} frcd={:#x} sid={:#x} reason={:#x} read_type={}\n",
            stale_fsts,
            stale_fault_address,
            stale_record,
            stale_sid,
            stale_reason,
            u8::from(stale_record & VT_D_FRCD_TYPE != 0),
        ));
        if stale_fsts & VT_D_FSTS_PPF == 0
            || stale_fsts & VT_D_FSTS_PFO != 0
            || stale_record & VT_D_FRCD_PRESENT == 0
            || stale_fault_address & VT_D_FRCD_ADDRESS_MASK != TEST_MAPPING_IOVA
            || stale_sid != expected_sid
            || stale_reason != VT_D_FRCD_REASON_READ_PERMISSION
            || stale_record & VT_D_FRCD_TYPE == 0
        {
            return Err(SetupError::Device);
        }

        // The stale transfers must not have reached the target page: the
        // copy region still holds the inverted pattern, not the retained
        // buffer bytes a surviving stale write would have delivered.
        let stale_blocked = inverted.iter().copied().enumerate().all(|(index, value)| unsafe {
            bytes.add(TEST_COPY_OFFSET + index).read_volatile() == value
        });
        if !stale_blocked {
            return Err(SetupError::Device);
        }

        // ADR-0182: consume the record through the owner-bound producer,
        // which re-checks RTADDR against the sealed root token, mints the
        // fault the supervisor attributes, and clears the record with the
        // dword write-one-to-clear Linux uses (FRCD + 12, bit 31). The
        // minted record must be exactly the raw record checked above.
        let mut minted = None;
        let mut extra = 0usize;
        let drain = drain_vtd_dma_faults(owner, &root, window, 4, |fault| {
            if minted.is_none() {
                minted = Some(fault);
            } else {
                extra += 1;
            }
        })?;
        let Some(minted) = minted else {
            return Err(SetupError::Device);
        };
        let requester = minted.requester();
        let (fault_address, access, reason) = (minted.address(), minted.access(), minted.reason());
        // What the supervisor's attribution sees (ADR-0182): a VT-d record
        // of this unit for this function, naming no domain.
        let logged = LoggedDmaFault::from(minted);
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAULT_DRAIN bound=1 faults={} other={} overflowed={} truncated={} sid={:#x} addr={:#x} reason={:#x} read={} unit={:#x} domain_named={}\n",
            drain.faults,
            drain.other,
            u8::from(drain.overflowed),
            u8::from(drain.truncated),
            (u16::from(requester.bus) << 8) | (u16::from(requester.device) << 3) | u16::from(requester.function),
            fault_address,
            reason,
            u8::from(access == crate::iommu_backend::DmaAccess::DeviceRead),
            logged.register_base(),
            u8::from(logged.domain_id().is_some()),
        ));
        if drain != (VtdFaultDrain { faults: 1, other: 0, overflowed: false, truncated: false })
            || extra != 0
            || logged.family() != IommuFamily::IntelVtd
            || logged.requester() != device
            || logged.register_base() != unit.register_base
            || logged.domain_id().is_some()
            || fault_address != TEST_MAPPING_IOVA
            || access != crate::iommu_backend::DmaAccess::DeviceRead
            || reason != VT_D_FRCD_REASON_READ_PERMISSION
        {
            return Err(SetupError::Device);
        }
        // The record is consumed: the primary fault status returns to a
        // clean state so later stages start from a known baseline.
        let cleared_fsts = window.read32(VTD_REG_FSTS)?;
        let cleared_record = window.read64(0x228)?;
        if cleared_fsts & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0
            || cleared_record & VT_D_FRCD_PRESENT != 0
        {
            return Err(SetupError::Device);
        }
        Ok(released)
    })();

    // Leave the target reserved if a failed transaction leaves uncertain
    // DMA or translation state.
    let restored = recover_edu_dma_controls(address, config, window, bus_master_may_be_enabled, true);
    let released_range = result?.into_physical_range();
    if !restored
        || released_range != (target.physical, PAGE_BYTES)
        || pmm::free_frame(target.physical).is_err()
    {
        return Err(SetupError::Device);
    }
    // ADR-0142: the domain retires only with no mapping outstanding. The
    // id goes back to its allocator later (ADR-0156), once the device is
    // detached from it, after the isolation stages that still use the
    // device's context entry; while it is leased, none is free.
    if domain_ids.allocate().is_ok() {
        return Err(SetupError::Device);
    }
    let retired = domain.retire().map_err(|(_, error)| error)?;
    if retired.domain_id() != TEST_DOMAIN {
        return Err(SetupError::Device);
    }
    serial::write_line(
        "WOLFOS_QEMU_IOMMU_STALE_REJECT_OK stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0",
    );
    serial::write_line(
        "WOLFOS_QEMU_IOMMU_REVOKE_OK domain=1 publish_iotlb=1 revoke_iotlb=1 target_released=1 bme=0 te=0",
    );
    serial::write_line(
        "WOLFOS_QEMU_IOMMU_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0 te=0",
    );
    Ok((retired, domain_ids))
}

fn program_root_and_invalidate(
    hhdm: u64,
    entries: &[&Entry],
    width: u8,
    endpoint: TranslatedEndpoint,
    device: PciFunction,
    edu_address: pci::PciAddress,
    edu_config: pci::QemuEduConfig,
    edu_mmio: *mut u8,
    window: &mut IommuMmioWindow<'_>,
    mapper: &mut OffsetPageTable<'_>,
    ioapic: &VtdIoApicRoute,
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
    let unit = DeclaredUnit {
        segment: device.segment,
        register_base: window.physical_base(),
        physical_address_width: width,
    };
    // Exclusive owner for the whole smoke: every publication,
    // enable and the final shutdown proof run through it. If the
    // smoke fails with a root possibly live, dropping it poisons the
    // unit (never re-claimable).
    let mut owner = match claim_vtd_unit(unit) {
        Ok(owner) => owner,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL owner={error:?}\n"));
            return false;
        }
    };

    #[allow(clippy::too_many_arguments)]
    fn verify_edu_dma_fault(
        address: pci::PciAddress,
        config: pci::QemuEduConfig,
        edu_mmio: *mut u8,
        window: &mut IommuMmioWindow<'_>,
        unit: DeclaredUnit,
        owner: &mut VtdUnitOwner,
        root: VtdRootTableVerified,
    ) -> bool {
        let initial_fsts = match window.read32(VTD_REG_FSTS) {
            Ok(status) => status,
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_IOMMU_FAIL fault_status_read={error:?}\n"
                ));
                return false;
            }
        };
        let initial_frcd = match window.read64(0x228) {
            Ok(record) => record,
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_IOMMU_FAIL fault_record_read={error:?}\n"
                ));
                return false;
            }
        };
        if initial_fsts & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0
            || initial_frcd & VT_D_FRCD_PRESENT != 0
        {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL preexisting_fault");
            return false;
        }

        let mut timeout_translation = false;
        let mut timeout_bus_master = false;
        let timeout_attempt = (|| -> Result<(), SetupError> {
            timeout_translation = true;
            enable_vtd_unit_os_after_root_verified(
                owner,
                window,
                unit,
                MAX_REGISTER_POLLS,
                root,
            )?;
            timeout_bus_master = true;
            if !pci::qemu_edu_write_command(
                address,
                config.command | (1 << 1) | (1 << 2),
            ) {
                return Err(SetupError::Device);
            }
            if wait_register32(
                window,
                VTD_REG_GSTS,
                GCMD_TRANSLATION_ENABLE,
                false,
                0,
            ) != Err(PollError::Timeout)
            {
                return Err(SetupError::Device);
            }
            Ok(())
        })();
        let timeout_recovered = recover_edu_dma_controls(
            address,
            config,
            window,
            timeout_bus_master,
            timeout_translation,
        );
        if timeout_attempt.is_err() || !timeout_recovered {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL timeout_recovery={timeout_attempt:?} recovered={}\n",
                u8::from(timeout_recovered)
            ));
            return false;
        }
        serial::write_line(
            "WOLFOS_QEMU_IOMMU_TIMEOUT_RECOVERY_OK injected=zero_budget te=0 bme=0",
        );

        let mut translation_may_be_enabled = false;
        let mut bus_master_may_be_enabled = false;
        let attempt = (|| -> Result<(u32, u64, u64, u8), SetupError> {
            translation_may_be_enabled = true;
            enable_vtd_unit_os_after_root_verified(
                owner,
                window,
                unit,
                MAX_REGISTER_POLLS,
                root,
            )?;

            let active_command = config.command | (1 << 1) | (1 << 2);
            bus_master_may_be_enabled = true;
            if !pci::qemu_edu_write_command(address, active_command) {
                return Err(SetupError::Device);
            }

            edu_write64(edu_mmio, EDU_REG_DMA_SOURCE, EDU_DMA_SOURCE);
            edu_write64(edu_mmio, EDU_REG_DMA_DESTINATION, EDU_DMA_BUFFER);
            edu_write64(edu_mmio, EDU_REG_DMA_COUNT, EDU_DMA_BYTES);
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            edu_write32(edu_mmio, EDU_REG_DMA_COMMAND, 1);

            let mut completed = false;
            let mut polls = 0usize;
            for poll in 0..MAX_EDU_DMA_POLLS {
                polls = poll + 1;
                if edu_read32(edu_mmio, EDU_REG_DMA_COMMAND) & 1 == 0 {
                    completed = true;
                    break;
                }
                core::hint::spin_loop();
            }
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_EDU_DMA_COMPLETE completed={} polls={} command={:#x}\n",
                u8::from(completed),
                polls,
                edu_read32(edu_mmio, EDU_REG_DMA_COMMAND),
            ));
            if !completed {
                return Err(SetupError::Timeout);
            }

            let fsts = window.read32(VTD_REG_FSTS)?;
            let record_address = window.read64(0x220)?;
            let record = window.read64(0x228)?;
            let source_id = (u16::from(address.bus) << 8)
                | (u16::from(address.device) << 3)
                | u16::from(address.function);
            let fault_address = record_address & VT_D_FRCD_ADDRESS_MASK;
            let reason = ((record >> VT_D_FRCD_REASON_SHIFT) & 0xff) as u8;
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAULT_REGS fsts={:#x} fault_addr={:#x} frcd={:#x} sid={:#x} reason={:#x} expected_sid={:#x} expected_iova={:#x}\n",
                fsts, record_address, record, record as u16, reason,
                source_id, EDU_DMA_SOURCE,
            ));
            if fsts & VT_D_FSTS_PPF == 0
                || record & VT_D_FRCD_PRESENT == 0
                || record as u16 != source_id
                || fault_address != EDU_DMA_SOURCE
                || reason != VT_D_FRCD_REASON_READ_PERMISSION
            {
                return Err(SetupError::Device);
            }
            Ok((fsts, record_address, record, reason))
        })();

        if !recover_edu_dma_controls(
            address,
            config,
            window,
            bus_master_may_be_enabled,
            translation_may_be_enabled,
        ) {
            return false;
        }

        match attempt {
            Ok((fsts, fault_address, record, reason)) => {
                // The record is consumed evidence: clear it with the
                // architectural write-one-to-clear of the FRCD Fault bit
                // (as the stale-reject stage does) and prove the primary
                // fault status is clean, so the interrupt-remapping
                // stages start from a known baseline instead of
                // inheriting this fault.
                let cleared = window.write64(0x228, VT_D_FRCD_PRESENT).is_ok()
                    && matches!(
                        (window.read32(VTD_REG_FSTS), window.read64(0x228)),
                        (Ok(status), Ok(after))
                            if status & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) == 0
                                && after & VT_D_FRCD_PRESENT == 0
                    );
                if !cleared {
                    serial::write_line("WOLFOS_QEMU_IOMMU_FAIL dma_fault_not_cleared");
                    return false;
                }
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_IOMMU_DMA_ISOLATION_OK edu={:02x}:{:02x}.{} iova={:#x} fsts={:#x} fault_addr={:#x} frcd={:#x} reason={:#x} bme_disabled=1 te_disabled=1 fault_cleared=1\n",
                    address.bus,
                    address.device,
                    address.function,
                    EDU_DMA_SOURCE,
                    fsts,
                    fault_address & VT_D_FRCD_ADDRESS_MASK,
                    record,
                    reason,
                ));
                true
            }
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_IOMMU_FAIL dma_attempt={error:?} bme_disabled=1 te_disabled=1\n"
                ));
                false
            }
        }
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
        // ADR-0141/0143: the domain is bound to the unit the DMAR
        // resolution assigned to this endpoint, which must be the unit
        // this smoke owns. ADR-0172: it exists before its tables, so the
        // second-level frames are pinned for it and go back to the PMM
        // only with its id's release receipt.
        let mut domain_ids = DomainIdAllocator::<1>::new(unit.register_base, TEST_DOMAIN)?;
        if unit.register_base != endpoint.unit_base() {
            return Err(SetupError::Device);
        }
        let domain = DmaDomain::<1>::new(&endpoint, domain_ids.allocate()?, 48)?;
        let mut second_level =
            PinnedTableFrames::<4>::acquire(&mut pmm::KernelFrames, domain.detach_target())?;
        let physical_pages = *second_level.physical();
        let mut pages = second_level.pages_mut();
        let mut tables =
            DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, device, &mut pages, width)?;
        if tables.pinned_for() != Some(domain.detach_target()) {
            return Err(SetupError::Device);
        }

        // Set up the validated device's context while translation is disabled.
        let context_page = unsafe { &mut *context.virtual_page.as_ptr() };
        let mut context_table = VtdContextTable::new(
            context_page,
            context.physical,
            device.segment,
            width,
        )?;
        context_table.install_second_level(device, TEST_DOMAIN, tables.root_address())?;

        let root_page = unsafe { &mut *root.virtual_page.as_ptr() };
        let mut root_table =
            VtdRootTable::new(root_page, root.physical, device.segment, width)?;
        root_table.install_context_table(device.bus, &context_table)?;
        if !root_table.contains_context_table(device.bus, context.physical) {
            return Err(SetupError::Register(IommuError::CorruptTable));
        }
        // Audit readback: the installed context entry must exactly
        // match the second-level encoding for this device/domain.
        if !context_table.contains_second_level(device, TEST_DOMAIN, tables.root_address()) {
            return Err(SetupError::Register(IommuError::CorruptTable));
        }
        // ADR-0169: every table page is the PMM-held frame its physical
        // address names. A page claiming a neighbour's frame and a frame
        // already given back to the PMM are both refused.
        frames_identified(
            hhdm, &root_table, &context_table, &tables, root.physical, context.physical,
            physical_pages.len(),
        )?;
        // ADR-0154: both tables stay borrowed for the revocation proof, so
        // every flush can check the live root -> context -> table path.

        // Sealed publication: idle GSTS, RTADDR write, SRTP alone,
        // RTPS on two consecutive reads, RTADDR readback, global
        // context-cache invalidation to completion, GSTS = RTPS only.
        let root_token = publish_and_verify_vtd_root_table(
            &mut owner,
            window,
            unit,
            root.physical,
            MAX_REGISTER_POLLS,
        )?;

        let status = window.read32(VTD_REG_GSTS)?;
        if status & GCMD_TRANSLATION_ENABLE != 0 {
            return Err(SetupError::Register(IommuError::CorruptTable));
        }
        let (retired, domain_ids) = verify_mapping_revocation(
            hhdm, domain, domain_ids, device, edu_address, edu_config, edu_mmio, &mut tables, window, unit,
            &mut owner, root_token, &root_table, &context_table,
        )?;
        let second_level_root = tables.root_address();
        Ok((
            root.physical, context.physical, status, root_token, root_table, context_table,
            second_level_root, retired, domain_ids, second_level,
        ))
    })();

    match result {
        Ok((
            root, context, status, root_token, root_table, mut context_table, second_level_root,
            retired, mut domain_ids, second_level,
        )) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_PROGRAM_OK root={:#x} context={:#x} device={:04x}:{:02x}:{:02x}.{} root_status=1 invalidation_complete=1 timeout_path=bounded_zero_budget te=0 bme=0\n",
                root,
                context,
                device.segment,
                device.bus,
                device.device,
                device.function,
            ));
            if status & GCMD_TRANSLATION_ENABLE != 0
                || !verify_edu_dma_fault(
                    edu_address, edu_config, edu_mmio, window, unit, &mut owner, root_token,
                )
            {
                return false;
            }
            let Some(lease) = release_detached_domain_id(
                edu_address, edu_config, edu_mmio, device, window, unit, &mut owner, root_token,
                &root_table, &mut context_table, second_level_root, retired, &mut domain_ids,
                second_level,
            ) else {
                return false;
            };
            // ADR-0166: IR runs while the root table is still live, so the
            // translation-under-IR stage can use it; the root shutdown
            // comes last and tolerates the IRTPS that IR left latched.
            let under_ir = UnderIrStage {
                hhdm,
                width,
                endpoint,
                device,
                edu_address,
                edu_config,
                edu_mmio,
                root: root_token,
                root_table: &root_table,
                context_table: &mut context_table,
                domain_ids: &mut domain_ids,
            };
            verify_interrupt_remapping(
                hhdm,
                window,
                unit,
                &mut owner,
                mapper,
                &IrMsiTarget {
                    address: edu_address,
                    config: edu_config,
                    mmio: edu_mmio,
                    requester_id: (u16::from(device.bus) << 8)
                        | (u16::from(device.device) << 3)
                        | u16::from(device.function),
                    entries,
                },
                under_ir,
                lease,
                ioapic,
            ) && verify_root_shutdown(window, unit, &mut owner)
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL root_or_invalidation={error:?}\n"
            ));
            false
        }
    }
}

/// Final proof for the owner: translation was switched off by the
/// recovery path and GSTS shows nothing but RTPS on two consecutive
/// reads. Revokes the root token and clears the owner's live-root
/// mark, so the owner drops without poisoning the unit.
fn verify_root_shutdown(
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    owner: &mut VtdUnitOwner,
) -> bool {
    match verify_vtd_unit_shutdown(owner, window, unit, MAX_REGISTER_POLLS) {
        Ok(proof) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_SHUTDOWN_VERIFIED base={:#x} root_tokens_revoked=1 root_live={}\n",
                proof.register_base(),
                u8::from(owner.root_may_be_live()),
            ));
            !owner.root_may_be_live()
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL shutdown_verify={error:?}\n"
            ));
            false
        }
    }
}

/// The three PMM frames the IR producer publishes, reached through
/// the HHDM. Every write is volatile and its cache line is flushed
/// (CLFLUSH, then MFENCE) before the method returns, so no
/// coherency capability is relied on.
struct SmokeIrPlatform<'w, 'a> {
    window: &'w mut IommuMmioWindow<'a>,
    frames: VtdIrFrames,
    table: *mut [u64; 2],
    queue: *mut [u64; 2],
    status: *mut u32,
}

fn flush_line(address: *const u8) {
    // SAFETY: CLFLUSH and MFENCE only write back and order caches;
    // the address is a mapped HHDM byte of a frame this smoke owns.
    unsafe {
        asm!("clflush [{}]", in(reg) address, options(nostack, preserves_flags));
        asm!("mfence", options(nostack, preserves_flags));
    }
}

impl IommuUnitRegisters for SmokeIrPlatform<'_, '_> {
    fn register_base(&self) -> u64 {
        self.window.physical_base()
    }
    fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        self.window.read32(offset)
    }
    fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        self.window.write32(offset, value)
    }
    fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        self.window.read64(offset)
    }
    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        self.window.write64(offset, value)
    }
}

impl VtdIrPlatform for SmokeIrPlatform<'_, '_> {
    fn ir_frames(&self) -> VtdIrFrames {
        self.frames
    }
    fn write_irte(&mut self, index: usize, entry: [u64; 2]) {
        assert!(index < VTD_IR_TABLE_ENTRIES);
        // SAFETY: index is inside the owned 4 KiB table frame.
        unsafe {
            let slot = self.table.add(index);
            slot.write_volatile(entry);
            flush_line(slot.cast());
        }
    }
    fn read_irte(&mut self, index: usize) -> [u64; 2] {
        assert!(index < VTD_IR_TABLE_ENTRIES);
        // SAFETY: as above.
        unsafe { self.table.add(index).read_volatile() }
    }
    fn write_descriptor(&mut self, slot: u16, descriptor: [u64; 2]) {
        assert!(usize::from(slot) < 256);
        // SAFETY: slot is inside the owned 4 KiB queue frame.
        unsafe {
            let entry = self.queue.add(usize::from(slot));
            entry.write_volatile(descriptor);
            flush_line(entry.cast());
        }
    }
    fn read_descriptor(&mut self, slot: u16) -> [u64; 2] {
        assert!(usize::from(slot) < 256);
        // SAFETY: as above.
        unsafe { self.queue.add(usize::from(slot)).read_volatile() }
    }
    fn write_status(&mut self, value: u32) {
        // SAFETY: the status word lies in its own owned frame.
        unsafe {
            self.status.write_volatile(value);
            flush_line(self.status.cast());
        }
    }
    fn read_status(&mut self) -> u32 {
        // SAFETY: as above.
        unsafe { self.status.read_volatile() }
    }
}

/// Inputs the translation-under-IR stage (ADR-0166) takes from the
/// root-table stages: the still-live root token and its tables, the
/// endpoint, and the id the retired test domain released (ADR-0156),
/// leased again for this stage's domain.
struct UnderIrStage<'t, 'p> {
    hhdm: u64,
    width: u8,
    endpoint: TranslatedEndpoint,
    device: PciFunction,
    edu_address: pci::PciAddress,
    edu_config: pci::QemuEduConfig,
    edu_mmio: *mut u8,
    root: VtdRootTableVerified,
    root_table: &'t VtdRootTable<'p>,
    context_table: &'t mut VtdContextTable<'p>,
    domain_ids: &'t mut DomainIdAllocator<1>,
}

/// Read and clear one primary fault record, requiring it to be the
/// test device's fault at `iova` with `reason`.
fn take_fault<P: IommuUnitRegisters>(
    platform: &mut P,
    device: PciFunction,
    iova: u64,
    reason: u8,
) -> Result<(u32, u64, u64), SetupError> {
    let fsts = platform.read32(VTD_REG_FSTS)?;
    let fault_address = platform.read64(0x220)?;
    let record = platform.read64(0x228)?;
    let sid = (u16::from(device.bus) << 8) | (u16::from(device.device) << 3) | u16::from(device.function);
    let found = ((record >> VT_D_FRCD_REASON_SHIFT) & 0xff) as u8;
    if fsts & VT_D_FSTS_PPF == 0
        || fsts & VT_D_FSTS_PFO != 0
        || record & VT_D_FRCD_PRESENT == 0
        || record as u16 != sid
        || fault_address & VT_D_FRCD_ADDRESS_MASK != iova
        || found != reason
    {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL qi_fault fsts={fsts:#x} fault_addr={fault_address:#x} frcd={record:#x} reason={found:#x} want={reason:#x}\n"
        ));
        return Err(SetupError::Device);
    }
    platform.write64(0x228, VT_D_FRCD_PRESENT)?;
    if platform.read32(VTD_REG_FSTS)? & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0
        || platform.read64(0x228)? & VT_D_FRCD_PRESENT != 0
    {
        return Err(SetupError::Device);
    }
    Ok((fsts, fault_address & VT_D_FRCD_ADDRESS_MASK, record))
}

/// Apply one ledger request, then complete it through the queued
/// domain-IOTLB producer (ADR-0164); any failure records it failed.
#[allow(clippy::too_many_arguments)]
fn complete_queued_invalidation(
    domain: &mut DmaDomain<1>,
    request: InvalidationRequest,
    tables: &mut DmaPageTables<'_>,
    platform: &mut SmokeIrPlatform<'_, '_>,
    owner: &mut VtdUnitOwner,
    unit: DeclaredUnit,
    ir: &VtdIrEnabled,
    stage: &UnderIrStage<'_, '_>,
    before_flush: impl FnOnce(&DmaPageTables<'_>, &mut SmokeIrPlatform<'_, '_>, &mut VtdUnitOwner) -> Result<(), SetupError>,
) -> Result<(InvalidationCompletion, VtdDmaDrain), SetupError> {
    let flushed = tables.apply(request).map_err(SetupError::from).and_then(|applied| {
        before_flush(tables, platform, owner)?;
        flush_vtd_domain_iotlb_queued(
            owner, platform, unit, &stage.root, ir, stage.root_table, &*stage.context_table, applied,
            MAX_REGISTER_POLLS,
        )
        .map_err(SetupError::from)
    });
    match flushed {
        Ok(evidence) if evidence.queued() && evidence.granularity() == VtdIotlbGranularity::Domain => {
            let drain = evidence.drain();
            Ok((domain.record_invalidation_complete(evidence)?, drain))
        }
        Ok(_) => {
            domain.record_invalidation_failed(request)?;
            Err(SetupError::Device)
        }
        Err(error) => {
            domain.record_invalidation_failed(request)?;
            Err(error)
        }
    }
}

/// ADR-0166: with interrupt remapping live (so register invalidation
/// is gone), run one whole domain lifecycle on the EDU through the
/// queued producers: attach the device (queued context-cache flush),
/// enable translation keeping QIE and IRE, publish a mapping (queued
/// domain IOTLB flush), copy through it, revoke it (queued flush) and
/// show the stale read faulted and the stale write blocked, detach
/// (queued context-cache then IOTLB flush) and show the next read
/// faulted context-not-present, release the id only with that detach
/// evidence, and switch translation off again with IR kept.
fn verify_translation_under_ir(
    platform: &mut SmokeIrPlatform<'_, '_>,
    owner: &mut VtdUnitOwner,
    unit: DeclaredUnit,
    ir: &VtdIrEnabled,
    stage: UnderIrStage<'_, '_>,
    lease: DomainIdLease,
) -> bool {
    let device = stage.device;
    let (address, config, edu_mmio) = (stage.edu_address, stage.edu_config, stage.edu_mmio);
    let mut translating = false;
    let mut bus_master = false;
    let mut target_frame = None;
    let attempt = (|| -> Result<_, SetupError> {
        if platform.read32(VTD_REG_FSTS)? & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0
            || !pci::qemu_edu_config(address).is_ok_and(|current| current.command == config.command)
        {
            return Err(SetupError::Device);
        }
        if stage.endpoint.unit_base() != unit.register_base {
            return Err(SetupError::Device);
        }
        let domain_id = lease.domain_id();
        let mut domain = DmaDomain::<1>::new(&stage.endpoint, lease, 48)?;
        // ADR-0170: the second-level frames are pinned for this domain and
        // go back to the PMM only with its id's release receipt.
        let mut second_level =
            PinnedTableFrames::<4>::acquire(&mut pmm::KernelFrames, domain.detach_target())?;
        let physical_pages = *second_level.physical();
        let mut pages = second_level.pages_mut();
        // ADR-0171: the tables carry the domain their frames are pinned for.
        let mut tables =
            DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, device, &mut pages, stage.width)?;
        if tables.pinned_for() != Some(domain.detach_target()) {
            return Err(SetupError::Device);
        }
        let target = allocate_test_table_page(stage.hhdm)?;
        target_frame = Some(target.physical);
        let bytes = target.virtual_page.cast::<u8>().as_ptr();
        for (index, value) in TEST_PAYLOAD.iter().copied().enumerate() {
            // SAFETY: the exclusive target page is not yet mapped for DMA.
            unsafe { bytes.add(index).write_volatile(value) };
        }
        let attach_gsts = platform.read32(VTD_REG_GSTS)?;
        let attached = attach_vtd_domain_queued(
            owner, platform, unit, &stage.root, ir, stage.root_table, stage.context_table, device,
            domain_id, tables.root_address(), MAX_REGISTER_POLLS,
        )?;
        if attached.domain_id() != domain_id || attached.second_level_root() != tables.root_address() {
            return Err(SetupError::Device);
        }
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_QI_ATTACH domain={} unit={:#x} context_cache=global queued=1 sealed=1 gsts={:#x}\n",
            domain_id, unit.register_base, attach_gsts,
        ));
        let permissions = PolicyPermissions { device_read: true, device_write: true };
        let pte = DmaPermissions { device_read: true, device_write: true };
        let (lease, publish) = domain.map(TEST_MAPPING_IOVA, target.physical, PAGE_BYTES, permissions)?;
        let mut te_gsts = 0;
        let (_, publish_drain) = complete_queued_invalidation(
            &mut domain, publish, &mut tables, platform, owner, unit, ir, &stage,
            |tables, platform, owner| {
                if !tables.contains_mapping(device, TEST_MAPPING_IOVA, target.physical, pte) {
                    return Err(SetupError::Register(IommuError::CorruptTable));
                }
                translating = true;
                enable_vtd_translation_under_ir(owner, platform, unit, &stage.root, ir, MAX_REGISTER_POLLS)?;
                te_gsts = platform.read32(VTD_REG_GSTS)?;
                Ok(())
            },
        )?;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_TE_UNDER_IR gsts={:#x} tes=1 rtps=1 qies={} irtps={} ires={}\n",
            te_gsts,
            u8::from(te_gsts & VTD_GSTS_QIES != 0),
            u8::from(te_gsts & VTD_GSTS_IRTPS != 0),
            u8::from(te_gsts & VTD_GSTS_IRES != 0),
        ));
        let policy_device = PciDevice {
            segment: device.segment,
            bus: device.bus,
            device: device.device,
            function: device.function,
        };
        let copy_iova = TEST_MAPPING_IOVA + TEST_COPY_OFFSET as u64;
        let length = TEST_PAYLOAD.len() as u64;
        if !domain.permits_access(policy_device, TEST_MAPPING_IOVA, length, DmaAccess::DeviceRead)
            || !domain.permits_access(policy_device, copy_iova, length, DmaAccess::DeviceWrite)
        {
            return Err(SetupError::Device);
        }
        let run_pair = |bus_master: &mut bool| -> Result<(), SetupError> {
            *bus_master = true;
            if !pci::qemu_edu_write_command(address, config.command | (1 << 1) | (1 << 2)) {
                return Err(SetupError::Device);
            }
            transfer_test_payload(edu_mmio, TEST_MAPPING_IOVA, EDU_DMA_BUFFER, 0)?;
            transfer_test_payload(edu_mmio, EDU_DMA_BUFFER, copy_iova, EDU_DMA_TO_RAM)?;
            if !pci::qemu_edu_write_command(address, config.command) {
                return Err(SetupError::Device);
            }
            *bus_master = false;
            Ok(())
        };
        run_pair(&mut bus_master)?;
        // SAFETY: bus mastering is off; the page is still exclusively owned.
        let copied = TEST_PAYLOAD.iter().copied().enumerate().all(|(index, value)| unsafe {
            bytes.add(index).read_volatile() == value
                && bytes.add(TEST_COPY_OFFSET + index).read_volatile() == value
        });
        if !copied || platform.read32(VTD_REG_FSTS)? & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0 {
            return Err(SetupError::Device);
        }
        serial::write_line("WOLFOS_QEMU_IOMMU_QI_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0");

        let revoke = domain.unmap(lease)?;
        let (InvalidationCompletion::Revoked(released), revoke_drain) = complete_queued_invalidation(
            &mut domain, revoke, &mut tables, platform, owner, unit, ir, &stage,
            |tables, _, _| {
                if tables.contains_mapping(device, TEST_MAPPING_IOVA, target.physical, pte) {
                    return Err(SetupError::Register(IommuError::CorruptTable));
                }
                Ok(())
            },
        )?
        else {
            return Err(SetupError::Device);
        };
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_QI_IOTLB_EVIDENCE domain={} unit={:#x} publish=domain revoke=domain queued=1 sealed=1 caller_asserted=0 publish_drain={} revoke_drain={}\n",
            domain_id,
            unit.register_base,
            drain_name(publish_drain),
            drain_name(revoke_drain),
        ));
        if domain.permits_access(policy_device, TEST_MAPPING_IOVA, PAGE_BYTES, DmaAccess::DeviceRead) {
            return Err(SetupError::Device);
        }
        // The same pair again, translation still on: the unit itself must
        // refuse it. Both regions are inverted first so a stale read or a
        // stale write would show.
        let inverted: [u8; TEST_PAYLOAD.len()] = core::array::from_fn(|index| !TEST_PAYLOAD[index]);
        for (index, value) in inverted.iter().copied().enumerate() {
            // SAFETY: as above; both offsets stay inside the page.
            unsafe {
                bytes.add(index).write_volatile(value);
                bytes.add(TEST_COPY_OFFSET + index).write_volatile(value);
            }
        }
        run_pair(&mut bus_master)?;
        let (fsts, fault_address, record) =
            take_fault(platform, device, TEST_MAPPING_IOVA, VT_D_FRCD_REASON_READ_PERMISSION)?;
        // SAFETY: as above.
        let blocked = inverted.iter().copied().enumerate().all(|(index, value)| unsafe {
            bytes.add(TEST_COPY_OFFSET + index).read_volatile() == value
        });
        if !blocked || record & VT_D_FRCD_TYPE == 0 {
            return Err(SetupError::Device);
        }
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_QI_STALE_FAULT fsts={:#x} fault_addr={:#x} frcd={:#x} reason={:#x} read_type=1 stale_write_blocked=1 fault_cleared=1 bme=0\n",
            fsts, fault_address, record, VT_D_FRCD_REASON_READ_PERMISSION,
        ));
        if released.into_physical_range() != (target.physical, PAGE_BYTES) {
            return Err(SetupError::Device);
        }

        let retired = domain.retire().map_err(|(_, error)| error)?;
        let detached = detach_vtd_domain_queued(
            owner, platform, unit, &stage.root, ir, stage.root_table, stage.context_table,
            retired.detach_target(), tables.root_address(), MAX_REGISTER_POLLS,
        )?;
        if !detached.queued() || !stage.context_table.is_absent(device) {
            return Err(SetupError::Device);
        }
        bus_master = true;
        if !pci::qemu_edu_write_command(address, config.command | (1 << 1) | (1 << 2)) {
            return Err(SetupError::Device);
        }
        transfer_test_payload(edu_mmio, TEST_MAPPING_IOVA, EDU_DMA_BUFFER, 0)?;
        if !pci::qemu_edu_write_command(address, config.command) {
            return Err(SetupError::Device);
        }
        bus_master = false;
        let (fsts, fault_address, _) =
            take_fault(platform, device, TEST_MAPPING_IOVA, VT_D_FRCD_REASON_CONTEXT_NOT_PRESENT)?;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_QI_DOMAIN_DETACHED domain={} unit={:#x} context_cache={} iotlb={} queued=1 sealed=1 fsts={:#x} fault_addr={:#x} reason={:#x} context_not_present=1 fault_cleared=1 bme=0\n",
            domain_id,
            unit.register_base,
            context_cache_name(detached.context_cache()),
            granularity_name(detached.granularity()),
            fsts,
            fault_address,
            VT_D_FRCD_REASON_CONTEXT_NOT_PRESENT,
        ));
        let receipt = stage.domain_ids.release(retired, detached)?;
        // Only now can the IOMMU no longer reach the second-level frames.
        let frames_released = second_level
            .release(&mut pmm::KernelFrames, &receipt)
            .map_err(|_| SetupError::Device)?;
        if frames_released != physical_pages.len() {
            return Err(SetupError::Device);
        }
        let reused = stage.domain_ids.allocate()?;
        if reused.domain_id() != domain_id {
            return Err(SetupError::Device);
        }
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_QI_DOMAIN_RETIRED domain={} outstanding=0 released_only_after_detach=1 reused=1 table_frames_released={}\n",
            domain_id, frames_released,
        ));
        translating = false;
        let gsts =
            disable_vtd_translation_under_ir(owner, platform, unit, &stage.root, ir, MAX_REGISTER_POLLS)?;
        Ok(gsts)
    })();
    // Recovery: bus mastering off first, then translation off with QIE
    // and IRE kept, so the IR shutdown that follows still drains the
    // queue. A failure here leaves the stage failed.
    let bus_master_off = !bus_master || pci::qemu_edu_write_command(address, config.command);
    let translation_off = !translating
        || disable_vtd_translation_under_ir(owner, platform, unit, &stage.root, ir, MAX_REGISTER_POLLS)
            .is_ok();
    match attempt {
        Ok(gsts) if bus_master_off && translation_off => {
            let freed = target_frame.is_some_and(|frame| pmm::free_frame(frame).is_ok());
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_TE_OFF_UNDER_IR gsts={:#x} tes=0 qies={} irtps={} ires={} target_released={} bme=0\n",
                gsts,
                u8::from(gsts & VTD_GSTS_QIES != 0),
                u8::from(gsts & VTD_GSTS_IRTPS != 0),
                u8::from(gsts & VTD_GSTS_IRES != 0),
                u8::from(freed),
            ));
            freed
        }
        other => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL under_ir={:?} bme_off={} te_off={}\n",
                other.err(),
                u8::from(bus_master_off),
                u8::from(translation_off),
            ));
            false
        }
    }
}

/// Interrupt-remapping stage (ADR-0123), run with the same owner while
/// its root table is still live and translation off (ADR-0166 moved it
/// before the root shutdown): publish an empty table through queued
/// invalidation, re-check it live, show a second enable refused, prove
/// the remapped EDU MSI, run the translation-under-IR stage, take IR
/// down, and show the old token and a re-enable (IRTPS latched)
/// refused. The three frames stay with the PMM owner.
fn verify_interrupt_remapping(
    hhdm: u64,
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    owner: &mut VtdUnitOwner,
    mapper: &mut OffsetPageTable<'_>,
    msi_target: &IrMsiTarget<'_>,
    under_ir: UnderIrStage<'_, '_>,
    lease: DomainIdLease,
    ioapic: &VtdIoApicRoute,
) -> bool {
    let pages = (|| -> Result<_, IommuError> {
        Ok([
            allocate_test_table_page(hhdm)?,
            allocate_test_table_page(hhdm)?,
            allocate_test_table_page(hhdm)?,
        ])
    })();
    let [table, queue, status] = match pages {
        Ok(pages) => pages,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ir_frames={error:?}\n"));
            return false;
        }
    };
    let mut platform = SmokeIrPlatform {
        window,
        frames: VtdIrFrames {
            table: table.physical,
            queue: queue.physical,
            status: status.physical,
        },
        table: table.virtual_page.as_ptr().cast(),
        queue: queue.virtual_page.as_ptr().cast(),
        status: status.virtual_page.as_ptr().cast(),
    };
    let token = match enable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS) {
        Ok(token) => token,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ir_enable={error:?}\n"));
            return false;
        }
    };
    let live = recheck_vtd_ir_enabled(owner, &mut platform, unit, &token);
    let iqh = platform.read64(VTD_REG_IQH);
    let ecap = platform.read64(VTD_REG_ECAP);
    let (Ok(gsts), Ok(iqh), Ok(ecap)) = (live, iqh, ecap) else {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL ir_recheck={live:?} iqh={iqh:?}\n"
        ));
        let _ = disable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IR_ENABLE_OK base={:#x} irta={:#x} iqa={:#x} entries={} gsts={:#x} ecap_qi={} ecap_ir={} qies={} irtps={} ires={} iec_global_queued=1 wait_status=1 iqh={:#x}\n",
        token.register_base(),
        token.irta(),
        token.iqa(),
        VTD_IR_TABLE_ENTRIES,
        gsts,
        (ecap >> 1) & 1,
        (ecap >> 3) & 1,
        u8::from(gsts & VTD_GSTS_QIES != 0),
        u8::from(gsts & VTD_GSTS_IRTPS != 0),
        u8::from(gsts & VTD_GSTS_IRES != 0),
        iqh,
    ));
    let second = enable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
    if second != Err(IommuError::UnitAlreadyEnabled) {
        serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ir_second_enable={second:?}\n"));
        let _ = disable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
        return false;
    }
    serial::write_line("WOLFOS_QEMU_IOMMU_IR_REENABLE_REFUSED reason=UnitAlreadyEnabled ires=1");
    if !verify_remapped_msi(mapper, &mut platform, owner, unit, &token, msi_target) {
        let _ = disable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
        return false;
    }
    // ADR-0190: the I/O APIC's messages through the same live unit.
    if !vtd_ioapic_stage::prove_vtd_ioapic_remapping(
        mapper,
        &mut platform,
        owner,
        unit,
        &token,
        msi_target.entries,
        ioapic,
    ) {
        let _ = disable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
        return false;
    }
    if !verify_translation_under_ir(&mut platform, owner, unit, &token, under_ir, lease) {
        let _ = disable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
        return false;
    }
    let proof = match disable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS) {
        Ok(proof) => proof,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ir_shutdown={error:?}\n"));
            return false;
        }
    };
    let shutdown_gsts = proof.gsts();
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IR_DISABLE_VERIFIED base={:#x} gsts={:#x} ires={} qies={} irtps_latched={} ir_tokens_revoked=1 ir_live={}\n",
        proof.register_base(),
        shutdown_gsts,
        u8::from(shutdown_gsts & VTD_GSTS_IRES != 0),
        u8::from(shutdown_gsts & VTD_GSTS_QIES != 0),
        u8::from(shutdown_gsts & VTD_GSTS_IRTPS != 0),
        u8::from(owner.ir_may_be_live()),
    ));
    let stale = recheck_vtd_ir_enabled(owner, &mut platform, unit, &token);
    let latched = enable_vtd_interrupt_remapping(owner, &mut platform, unit, MAX_REGISTER_POLLS);
    if stale != Err(IommuError::BasesVerificationFailed)
        || latched != Err(IommuError::DeviceMismatch)
        || owner.ir_may_be_live()
    {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL ir_stale={stale:?} ir_latched={latched:?}\n"
        ));
        return false;
    }
    serial::write_line(
        "WOLFOS_QEMU_IOMMU_IR_NEGATIVES_OK stale_token=BasesVerificationFailed latched_reenable=DeviceMismatch ir_live=0",
    );
    shutdown_gsts & (VTD_GSTS_IRES | VTD_GSTS_QIES) == 0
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
    physical_address_width: u8,
    endpoint: TranslatedEndpoint,
    madt: Option<&crate::acpi_tables::MadtSummary>,
    ioapic_scopes: Option<&crate::acpi_tables::DmarIoApicScopes>,
) -> bool {
    // ADR-0143: the register window and the device both come from the
    // firmware resolution, not from separate caller-supplied values.
    let register_base = endpoint.unit_base();
    let device = PciFunction {
        segment: endpoint.segment(),
        bus: endpoint.bus(),
        device: endpoint.device(),
        function: endpoint.function(),
    };
    if device.segment != 0 || !aperture_is_not_ram(register_base, entries) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL unsupported_segment_or_aperture");
        return false;
    }
    // ADR-0190: COM1's I/O APIC and its DMAR source-id on this unit,
    // resolved before any register is touched.
    let ioapic = match VtdIoApicRoute::resolve(madt, ioapic_scopes, device.segment, register_base) {
        Ok(route) => route,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ioapic_route={error}
"));
            return false;
        }
    };
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL interrupts_enabled");
        return false;
    }
    if !pat_uc_mapping_supported() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL pat_entry_not_uncached");
        return false;
    }
    let pci_address = pci::PciAddress {
        bus: device.bus,
        device: device.device,
        function: device.function,
    };
    let edu = match pci::qemu_edu_config(pci_address) {
        Ok(config) => config,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL edu_config={error}\n"
            ));
            return false;
        }
    };
    if !aperture_is_not_ram(edu.bar0, entries) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL edu_bar_overlaps_ram");
        return false;
    }

    // SAFETY: `hhdm` is Limine's offset. Boot is still BSP-only and the
    // tables are changed only by this CPU; interrupts stay disabled except
    // for short interrupt windows, whose handlers count and EOI and touch no
    // page table. Nothing this
    // function calls while the mapper lives builds another one: helpers that
    // map take this mapper, and PCI configuration uses port I/O.
    let mut mapper = match unsafe { crate::paging::live_mapper_checked(hhdm) } {
        Ok(mapper) => mapper,
        Err(crate::paging::LiveMapperError::Root) => {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_cr3");
            return false;
        }
        Err(crate::paging::LiveMapperError::Offset) => {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_hhdm");
            return false;
        }
    };
    let Some(hhdm_register_va) = hhdm
        .checked_add(register_base)
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_register_address");
        return false;
    };
    let Some(hhdm_edu_va) = hhdm
        .checked_add(edu.bar0)
        .and_then(|address| VirtAddr::try_new(address).ok())
    else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_edu_address");
        return false;
    };

    if mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
        || mapper.translate_addr(VirtAddr::new(EDU_TEST_SLOT)).is_some()
        || mapper.translate_addr(VirtAddr::new(LAPIC_SLOT)).is_some()
        || mapper.translate_addr(hhdm_register_va).is_some()
        || mapper.translate_addr(hhdm_edu_va).is_some()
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

    let edu_page = Page::<Size4KiB>::containing_address(VirtAddr::new(EDU_TEST_SLOT));
    let edu_frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(edu.bar0));
    // SAFETY: the second vacant test slot maps the validated single EDU
    // register page, which is not RAM and has no HHDM alias.
    let edu_flush = unsafe { mapper.map_to(edu_page, edu_frame, flags, &mut TableAllocator) };
    let Ok(edu_flush) = edu_flush else {
        match mapper.unmap(page) {
            Ok((_, flush)) => flush.flush(),
            Err(_) => {
                serial::write_line("WOLFOS_QEMU_IOMMU_FAIL iommu_mapping_rollback_after_edu_map");
            }
        }
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL edu_map");
        return false;
    };
    edu_flush.flush();

    let iommu_mapping_ok = mapper.translate_addr(VirtAddr::new(TEST_SLOT))
        .map(|address| address.as_u64()) == Some(register_base);
    let edu_mapping_ok = mapper.translate_addr(VirtAddr::new(EDU_TEST_SLOT))
        .map(|address| address.as_u64()) == Some(edu.bar0);
    // ADR-0192/0193: the supervisor's register readback, against EDU's own
    // BAR0 through the kernel's read-only BAR window. Memory Space Enable is turned off and on
    // around it on EDU alone (bus mastering stays off) and then restored.
    let readback_ok = edu_mapping_ok
        && register_readback_stage(&mut mapper, entries, pci_address, edu)
        && function_presence_stage(pci_address);
    let snapshot = if iommu_mapping_ok && edu_mapping_ok && readback_ok {
        // SAFETY: the live page is exactly one supervisor-only, NX, UC
        // register aperture with no HHDM alias. The wrapper bounds all reads.
        let base = unsafe { NonNull::new_unchecked(TEST_SLOT as *mut u8) };
        unsafe { IommuMmioWindow::from_mapped(base, register_base, PAGE_BYTES as usize) }
            .and_then(|mut window| {
                let version = window.read32(VTD_REG_VERSION)?;
                let cap = window.read64(VTD_REG_CAP)?;
                let ecap = window.read64(VTD_REG_ECAP)?;
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_IOMMU_REGS version={:#x} cap={:#x} ecap={:#x} acpi_width={}\n",
                    version, cap, ecap, physical_address_width,
                ));
                let capabilities = match VtdCapabilities::from_snapshot(
                    register_base,
                    physical_address_width,
                    version,
                    cap,
                    ecap,
                ) {
                    Ok(capabilities) => capabilities,
                    Err(error) => {
                        serial::write_fmt(format_args!(
                            "WOLFOS_QEMU_IOMMU_CAPS_REJECT error={error:?}\n"
                        ));
                        return Err(error);
                    }
                };
                if !program_root_and_invalidate(
                    hhdm,
                    entries,
                    physical_address_width,
                    endpoint,
                    device,
                    pci_address,
                    edu,
                    EDU_TEST_SLOT as *mut u8,
                    &mut window,
                    &mut mapper,
                    &ioapic,
                ) {
                    return Err(IommuError::InvalidMmioMapping);
                }
                Ok((version, cap, ecap, capabilities))
            })
            .ok()
    } else {
        None
    };

    let edu_unmap = mapper.unmap(edu_page);
    let iommu_unmap = mapper.unmap(page);
    let mut unmap_ok = true;
    match edu_unmap {
        Ok((unmapped, flush)) => {
            flush.flush();
            unmap_ok &= unmapped.start_address().as_u64() == edu.bar0;
        }
        Err(_) => unmap_ok = false,
    }
    match iommu_unmap {
        Ok((unmapped, flush)) => {
            flush.flush();
            unmap_ok &= unmapped.start_address().as_u64() == register_base;
        }
        Err(_) => unmap_ok = false,
    }
    if !unmap_ok
        || !iommu_mapping_ok
        || !edu_mapping_ok
        || mapper.translate_addr(VirtAddr::new(TEST_SLOT)).is_some()
        || mapper.translate_addr(VirtAddr::new(EDU_TEST_SLOT)).is_some()
        || mapper.translate_addr(VirtAddr::new(LAPIC_SLOT)).is_some()
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL mapping_rollback");
        return false;
    }

    let Some((version, cap, ecap, validated)) = snapshot else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL hardware_probe_or_isolation");
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_CAPS_OK base={:#x} version={:#x} cap={:#x} ecap={:#x} width={} major={} minor={} uc=1 volatile=1 mapping_rollback=1 root_context=1 invalidation=1 dma_isolation=1 recovery=1 setup_writes=3 te=0 bme=0 test_dma_fault=1 production_dma=0\n",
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

/// ADR-0194 stage: `function_presence` on EDU's configuration space
/// against the identity QEMU 8.2.2 gives `edu`, against the same tuple
/// with another device id, and on a device number nothing occupies. The
/// smoke's command line is `-M q35 -nodefaults -vga std -device edu`:
/// host bridge 00:00.0, VGA 00:01.0, EDU 00:02.0 and ICH9 at 00:1f, so
/// 00:03.0 is empty. Read-only.
fn function_presence_stage(address: pci::PciAddress) -> bool {
    use crate::driver_security::FunctionPresence;
    const VACANT_DEVICE: u8 = 0x03;
    let name = |presence| match presence {
        FunctionPresence::Present => "present",
        FunctionPresence::Absent => "absent",
        FunctionPresence::Changed => "changed",
    };
    if address.device == VACANT_DEVICE {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL function_presence=edu_at_vacant_slot");
        return false;
    }
    let result =
        crate::driver_security::qemu_edu_presence(address.bus, address.device, address.function, VACANT_DEVICE);
    serial::write_fmt(format_args!(
        "WOLFOS_FUNCTION_PRESENCE edu={:02x}:{:02x}.{} admitted={} other_identity={} vacant={:02x}:{:02x}.0 vacant_result={}\n",
        address.bus,
        address.device,
        address.function,
        name(result.present),
        name(result.other_identity),
        address.bus,
        VACANT_DEVICE,
        name(result.vacant),
    ));
    let ok = result.present == FunctionPresence::Present
        && result.other_identity == FunctionPresence::Changed
        && result.vacant == FunctionPresence::Absent;
    if !ok {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL function_presence");
    }
    ok
}

/// ADR-0192 stage: `verify_registers` against EDU's identification
/// register at BAR0 offset 0, with each refusal it must make.
fn register_readback_stage(
    mapper: &mut OffsetPageTable<'_>,
    entries: &[&Entry],
    address: pci::PciAddress,
    edu: pci::QemuEduConfig,
) -> bool {
    const MEMORY_SPACE: u16 = 1 << 1;
    let decode_on_entry = edu.command & MEMORY_SPACE != 0;
    // This stage runs while `verify`'s own mapper is live, so reads go
    // through it instead of building a second one (ADR-0226).
    let mmio = crate::bar_window::KernelMmioRead::through(mapper, entries);
    let result = crate::driver_security::qemu_edu_readback(
        address.bus,
        address.device,
        address.function,
        edu.bar0,
        &mmio,
        |on| {
            let command = if on { edu.command | MEMORY_SPACE } else { edu.command & !MEMORY_SPACE };
            pci::qemu_edu_write_command(address, command)
        },
    );
    let restored = pci::qemu_edu_write_command(address, edu.command);
    if mmio.rolled_back() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL register_readback=bar_window_rollback");
        return false;
    }
    let Some(result) = result else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL register_readback=decode_write");
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_REGISTER_READBACK edu={:02x}:{:02x}.{} reader=bar_window decode_on_entry={} decode_off_refused={} matched={} mismatch_refused={} foreign_window_refused={} overlong_refused={} mmio_reads={} command_restored={}\n",
        address.bus,
        address.device,
        address.function,
        u8::from(decode_on_entry),
        u8::from(result.decode_off_refused),
        u8::from(result.matched),
        u8::from(result.mismatch_refused),
        u8::from(result.foreign_window_refused),
        u8::from(result.overlong_refused),
        result.mmio_reads,
        u8::from(restored),
    ));
    let ok = restored
        && result.decode_off_refused
        && result.matched
        && result.mismatch_refused
        && result.foreign_window_refused
        && result.overlong_refused
        && result.mmio_reads == 4;
    if !ok {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL register_readback");
    }
    ok
}

// The vectors, handlers, counters and xAPIC/PIC helpers are shared
// with the AMD-Vi MSI stage (ADR-0178) in `qemu_lapic_msi`.
use crate::qemu_lapic_msi::{
    IR_LAPIC_EOI, IR_MSI_COUNT, IR_MSI_VECTOR, IR_SPURIOUS_COUNT, IR_SPURIOUS_VECTOR,
    LAPIC_EOI, LAPIC_IRR, LAPIC_ISR, LAPIC_SVR, LAPIC_SVR_ENABLE, LAPIC_TPR, PIC_MASTER_DATA,
    PIC_SLAVE_DATA, port_in, port_out,
};
const IR_MSI_INDEX: u16 = 7;
const LAPIC_SLOT: u64 = 0x0000_4000_0000_8000;
const EDU_REG_IRQ_STATUS: usize = 0x24;
const EDU_REG_IRQ_RAISE: usize = 0x60;
const EDU_REG_IRQ_ACK: usize = 0x64;
/// `VTD_FR_IR_ENTRY_P` and `VTD_FR_IR_SID_ERR` (QEMU
/// intel_iommu_internal.h).
const IR_FAULT_NOT_PRESENT: u8 = 0x22;
const IR_FAULT_SOURCE_ID: u8 = 0x26;
const IR_POLLS: usize = 100_000;

fn lapic_read(offset: usize) -> u32 {
    crate::qemu_lapic_msi::read(LAPIC_SLOT, offset)
}

fn lapic_write(offset: usize, value: u32) {
    crate::qemu_lapic_msi::write(LAPIC_SLOT, offset, value)
}

fn lapic_vector_bit(bank: usize, vector: u8) -> bool {
    crate::qemu_lapic_msi::vector_bit(LAPIC_SLOT, bank, vector)
}

fn lapic_bank_empty(bank: usize) -> bool {
    crate::qemu_lapic_msi::bank_empty(LAPIC_SLOT, bank)
}

fn map_lapic(mapper: &mut OffsetPageTable<'_>, base: u64) -> bool {
    crate::qemu_lapic_msi::map(mapper, LAPIC_SLOT, base, &mut TableAllocator)
}

fn unmap_lapic(mapper: &mut OffsetPageTable<'_>, base: u64) -> bool {
    crate::qemu_lapic_msi::unmap(mapper, LAPIC_SLOT, base)
}

/// EDU, its MMIO page and the memory map, for the remapped-MSI stage.
struct IrMsiTarget<'e> {
    address: pci::PciAddress,
    config: pci::QemuEduConfig,
    mmio: *mut u8,
    requester_id: u16,
    entries: &'e [&'e Entry],
}

/// One fault record from FRCD 0 (`DMAR_FRCD_REG_NR` is 1 in QEMU):
/// (FSTS, low qword with the IR index in 63:48, high qword with F,
/// reason in 39:32 and source-id in 15:0).
fn read_ir_fault<P: IommuUnitRegisters>(platform: &mut P) -> Result<(u32, u64, u64), IommuError> {
    Ok((
        platform.read32(VTD_REG_FSTS)?,
        platform.read64(0x220)?,
        platform.read64(0x228)?,
    ))
}

fn clear_ir_fault<P: IommuUnitRegisters>(platform: &mut P) -> bool {
    if platform.write64(0x228, VT_D_FRCD_PRESENT).is_err() {
        return false;
    }
    matches!(read_ir_fault(platform), Ok((fsts, _, hi))
        if fsts & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) == 0 && hi & VT_D_FRCD_PRESENT == 0)
}

/// Raise the EDU interrupt once and expect it blocked with `reason`
/// recorded for this index and source, nothing latched at the LAPIC
/// and nothing delivered. Clears the record and acknowledges EDU.
fn expect_blocked_msi<P: IommuUnitRegisters>(
    platform: &mut P,
    target: &IrMsiTarget<'_>,
    reason: u8,
) -> Result<(u32, u64, u64), &'static str> {
    let delivered = IR_MSI_COUNT.load(Ordering::SeqCst);
    edu_write32(target.mmio, EDU_REG_IRQ_RAISE, 1);
    let mut record = None;
    for _ in 0..IR_POLLS {
        let fault = read_ir_fault(platform).map_err(|_| "fault_read")?;
        if fault.0 & VT_D_FSTS_PPF != 0 && fault.2 & VT_D_FRCD_PRESENT != 0 {
            record = Some(fault);
            break;
        }
        core::hint::spin_loop();
    }
    let latched = lapic_vector_bit(LAPIC_IRR, IR_MSI_VECTOR);
    edu_write32(target.mmio, EDU_REG_IRQ_ACK, 1);
    let acked = edu_read32(target.mmio, EDU_REG_IRQ_STATUS) == 0;
    let (fsts, lo, hi) = record.ok_or("no_fault_record")?;
    let cleared = clear_ir_fault(platform);
    if fsts & VT_D_FSTS_PFO != 0
        || (hi >> VT_D_FRCD_REASON_SHIFT) as u8 != reason
        || hi as u16 != target.requester_id
        || (lo >> 48) as u16 != IR_MSI_INDEX
        || latched
        || IR_MSI_COUNT.load(Ordering::SeqCst) != delivered
        || !acked
        || !cleared
    {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL ir_msi_blocked fsts={fsts:#x} lo={lo:#x} hi={hi:#x} want_reason={reason:#x} irr={} acked={} cleared={}\n",
            u8::from(latched), u8::from(acked), u8::from(cleared),
        ));
        return Err("blocked_msi_mismatch");
    }
    Ok((fsts, lo, hi))
}

/// Saved state the remapped-MSI stage restores on every path.
struct IrMsiSaved {
    lapic_base: u64,
    svr: u32,
    pic_master: u8,
    pic_slave: u8,
    msi_cap: u8,
}

/// Remapped-MSI stage (ADR-0124), run while interrupt remapping is
/// live and before it is disabled: one present IRTE delivers EDU's
/// remappable-format MSI to the BSP at `IR_MSI_VECTOR`; then the
/// same MSI is shown blocked with QEMU's fault reasons when the
/// entry is not present (0x22) and when its source-id names another
/// function (0x26). Restores MSI, bus mastering, the LAPIC SVR, the
/// PIC masks and the LAPIC mapping before returning.
fn verify_remapped_msi(
    mapper: &mut OffsetPageTable<'_>,
    platform: &mut SmokeIrPlatform<'_, '_>,
    owner: &mut VtdUnitOwner,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    target: &IrMsiTarget<'_>,
) -> bool {
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ir_msi_interrupts_enabled");
        return false;
    }
    let Some((apic_id, lapic_base)) = crate::lapic_probe::current_bsp_xapic() else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ir_msi_no_bsp_xapic");
        return false;
    };
    if !crate::lapic_mmio::safe_mmio_region(lapic_base, target.entries) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ir_msi_lapic_overlaps_ram");
        return false;
    }
    let msi_cap = match crate::qemu_edu_msi::capability(target.address) {
        Ok(cap) => cap,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ir_msi_cap={error}\n"));
            return false;
        }
    };
    match read_ir_fault(platform) {
        Ok((fsts, _, hi)) if fsts & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) == 0 && hi & VT_D_FRCD_PRESENT == 0 => {}
        other => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ir_msi_initial_fault={other:?}\n"));
            return false;
        }
    }
    if !map_lapic(mapper, lapic_base) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ir_msi_lapic_map");
        return false;
    }
    let saved = IrMsiSaved {
        lapic_base,
        svr: lapic_read(LAPIC_SVR),
        pic_master: port_in(PIC_MASTER_DATA),
        pic_slave: port_in(PIC_SLAVE_DATA),
        msi_cap,
    };
    let result = remapped_msi_body(platform, owner, unit, token, target, apic_id as u8, &saved);
    // Read the slot itself, so the restore line never claims an
    // empty slot that a failed step left present.
    let irte_clear =
        platform.read_irte(usize::from(IR_MSI_INDEX)) == crate::vtd_ir::VTD_IRTE_NOT_PRESENT;
    let restored = restore_msi_state(mapper, target, &saved, irte_clear);
    match result {
        Ok(()) if restored => true,
        Ok(()) => {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ir_msi_restore");
            false
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL ir_msi={error} restored={}\n",
                u8::from(restored)
            ));
            false
        }
    }
}

fn remapped_msi_body(
    platform: &mut SmokeIrPlatform<'_, '_>,
    owner: &mut VtdUnitOwner,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    target: &IrMsiTarget<'_>,
    apic_id: u8,
    saved: &IrMsiSaved,
) -> Result<(), &'static str> {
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
    IR_LAPIC_EOI.store(LAPIC_SLOT + LAPIC_EOI as u64, Ordering::SeqCst);
    lapic_write(LAPIC_SVR, (saved.svr & !0xff) | LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR));
    if lapic_read(LAPIC_SVR) & (LAPIC_SVR_ENABLE | 0xff) != LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR) {
        return Err("lapic_svr");
    }

    let installed = install_vtd_irte(
        owner, platform, unit, token, IR_MSI_INDEX, IR_MSI_VECTOR, apic_id,
        target.requester_id, MAX_REGISTER_POLLS,
    )
    .map_err(|_| "irte_install")?;
    let irte = installed.entry();
    let (msi_address, msi_data) = vtd_remapped_msi(IR_MSI_INDEX);
    if !crate::qemu_edu_msi::set(target.address, saved.msi_cap, true, msi_address, msi_data as u16) {
        return Err("msi_program");
    }
    if !pci::qemu_edu_write_command(target.address, target.config.command | (1 << 1) | (1 << 2)) {
        return Err("bus_master_on");
    }

    // Positive: latched at the LAPIC with IF clear, then taken once.
    edu_write32(target.mmio, EDU_REG_IRQ_RAISE, 1);
    let latched = (0..IR_POLLS).any(|_| lapic_vector_bit(LAPIC_IRR, IR_MSI_VECTOR));
    let fault_after = read_ir_fault(platform).map_err(|_| "fault_read")?;
    if !latched || fault_after.0 & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0 {
        return Err("remapped_msi_not_latched");
    }
    x86_64::instructions::interrupts::enable();
    for _ in 0..IR_POLLS {
        if IR_MSI_COUNT.load(Ordering::SeqCst) != 0 {
            break;
        }
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    let delivered = IR_MSI_COUNT.load(Ordering::SeqCst);
    let pending = lapic_vector_bit(LAPIC_IRR, IR_MSI_VECTOR) || lapic_vector_bit(LAPIC_ISR, IR_MSI_VECTOR);
    edu_write32(target.mmio, EDU_REG_IRQ_ACK, 1);
    let acked = edu_read32(target.mmio, EDU_REG_IRQ_STATUS) == 0;
    if delivered != 1 || pending || IR_SPURIOUS_COUNT.load(Ordering::SeqCst) != 0 || !acked {
        return Err("remapped_msi_delivery");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IR_MSI_REMAPPED edu={:02x}:{:02x}.{} sid={:#x} index={} msi_addr={:#x} msi_data={:#x} irte_lo={:#x} irte_hi={:#x} vector={:#x} apic_id={} irr_latched=1 delivered={} eoi=1 fsts={:#x}\n",
        target.address.bus, target.address.device, target.address.function,
        target.requester_id, IR_MSI_INDEX, msi_address, msi_data, irte[0], irte[1],
        IR_MSI_VECTOR, apic_id, delivered, fault_after.0,
    ));

    // Negative 1: the entry made not present again.
    remove_vtd_irte(owner, platform, unit, token, installed, MAX_REGISTER_POLLS)
        .map_err(|_| "irte_remove")?;
    let (fsts, lo, hi) = expect_blocked_msi(platform, target, IR_FAULT_NOT_PRESENT)?;
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IR_MSI_BLOCKED reason={:#x} index={} sid={:#x} fsts={:#x} frcd_lo={:#x} frcd_hi={:#x} irr=0 delivered=0 fault_cleared=1\n",
        (hi >> VT_D_FRCD_REASON_SHIFT) as u8, lo >> 48, hi as u16, fsts, lo, hi,
    ));

    // Negative 2: present, but bound to another requester.
    let foreign = target.requester_id ^ 1;
    let wrong = install_vtd_irte(
        owner, platform, unit, token, IR_MSI_INDEX, IR_MSI_VECTOR, apic_id, foreign,
        MAX_REGISTER_POLLS,
    )
    .map_err(|_| "irte_install_foreign")?;
    let blocked = expect_blocked_msi(platform, target, IR_FAULT_SOURCE_ID);
    let removed = remove_vtd_irte(owner, platform, unit, token, wrong, MAX_REGISTER_POLLS);
    let (fsts, lo, hi) = blocked?;
    removed.map_err(|_| "irte_remove_foreign")?;
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IR_MSI_SID_BLOCKED reason={:#x} index={} sid={:#x} irte_sid={:#x} fsts={:#x} frcd_hi={:#x} irr=0 delivered=0 fault_cleared=1\n",
        (hi >> VT_D_FRCD_REASON_SHIFT) as u8, lo >> 48, hi as u16, foreign, fsts, hi,
    ));
    Ok(())
}

/// Undo everything the remapped-MSI stage changed, in reverse order,
/// and report whether each part reads back as it was.
fn restore_msi_state(
    mapper: &mut OffsetPageTable<'_>,
    target: &IrMsiTarget<'_>,
    saved: &IrMsiSaved,
    irte_clear: bool,
) -> bool {
    let msi_off = crate::qemu_edu_msi::set(target.address, saved.msi_cap, false, 0, 0);
    let command = pci::qemu_edu_write_command(target.address, target.config.command);
    lapic_write(LAPIC_SVR, saved.svr);
    let svr_restored = lapic_read(LAPIC_SVR);
    let svr = svr_restored == saved.svr;
    let lapic_idle = !lapic_vector_bit(LAPIC_IRR, IR_MSI_VECTOR) && !lapic_vector_bit(LAPIC_ISR, IR_MSI_VECTOR);
    IR_LAPIC_EOI.store(0, Ordering::SeqCst);
    port_out(PIC_MASTER_DATA, saved.pic_master);
    port_out(PIC_SLAVE_DATA, saved.pic_slave);
    let pic = port_in(PIC_MASTER_DATA) == saved.pic_master && port_in(PIC_SLAVE_DATA) == saved.pic_slave;
    let unmapped = unmap_lapic(mapper, saved.lapic_base);
    let ok = msi_off && command && svr && lapic_idle && pic && unmapped && irte_clear;
    if ok {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_IR_MSI_RESTORED msi=0 bme=0 svr_saved={:#x} svr_restored={:#x} pic_restored=1 lapic_unmapped=1 irte_present=0\n",
            saved.svr, svr_restored,
        ));
    }
    ok
}
