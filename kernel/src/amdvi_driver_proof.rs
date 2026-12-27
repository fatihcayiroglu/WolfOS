//! QEMU proof: a native storage driver core running behind an AMD-Vi
//! domain, with every controller access translated and checked
//! (ADR-0399). It is the AMD-Vi counterpart of the VT-d driver proof
//! (`vtd_driver_proof`, ADR-0200, ADR-0395) and uses the same driver
//! interfaces: NVMe (`nvme_iommu_smoke`) or AHCI (`ahci_iommu_smoke`), one
//! per flavor.
//!
//! The EDU revocation proof (`amdvi_qemu_smoke`, ADR-0144 onwards) runs
//! first, during ACPI discovery, and must leave the unit shut down and
//! its ownership free. ACPI discovery then records the unit and the IVRS
//! resolution of the controller (`acpi_tables::TranslatedEndpoint`).
//! After the APs park, the BSP (interrupts off) stops every other bus
//! master on bus 0, claims the unit again and builds through the sealed
//! API: a device table that translates the controller only, blocks every
//! other covered device id and points every covered entry but the IVRS
//! I/O APIC requesters at a table of zero IRTEs (ADR-0175, ADR-0179); a
//! domain id leased from a `DomainIdAllocator`; and a `DmaDomain` bound
//! to the resolved endpoint. Each of the driver's frames is mapped at its
//! own I/O virtual address far above RAM, with the least access its role
//! needs. Every mapping reaches the I/O page tables only through the
//! ledger (`DmaPageTables::apply`), and the ledger records it only on the
//! unit's own sealed domain-invalidation evidence (ADR-0152, ADR-0153).
//!
//! With translation on, the unchanged driver proof runs on those
//! addresses and the unit's event log must stay empty. Then, with the
//! controller still running:
//!
//! - a read aimed at the physical address of a canary frame the domain
//!   does not map must leave the canary untouched, and the controller
//!   still completes a normal read afterwards;
//! - one read target is revoked through the ledger (unmap, table apply,
//!   sealed whole-domain invalidation with a completion wait), and a read
//!   to its old address must leave the frame's marker bytes untouched.
//!
//! Whatever the event log holds after each probe is drained through the
//! production producer and reported; QEMU 8.2.2 logs no I/O page fault for
//! an address with no leaf (ADR-0181), so the evidence is the untouched
//! memory and the controller's completion status, never a missing record.
//!
//! The controller is stopped, bus mastering cleared, every mapping revoked
//! with sealed evidence, the domain detached with sealed evidence before
//! its id returns, the unit shut down and its registers restored, and all
//! frames returned before success is reported. Frames are kept, not
//! freed, whenever the device or the unit could not be proven quiet.
//!
//! Proof flavor only: `driver_security::native_binding_available` stays
//! false and no production DMA path is enabled.

use core::cell::UnsafeCell;
use core::mem::ManuallyDrop;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use limine::memmap::Entry;
use x86_64::structures::paging::OffsetPageTable;

use crate::acpi_tables::{IvrsSpecialDevices, TranslatedEndpoint};
use crate::amdvi_ir::{AMDVI_BLOCKING_IRT_ENTRIES, amdvi_blocking_irt_ok};
use crate::amdvi_qemu_smoke::{
    COMPLETION_MARKER, DEVICE_TABLE_PAGES, DOMAIN_ID, EVENT_LOG_RECORDS, MAX_REGISTER_POLLS,
    PmmFrames, REGISTER_BYTES, StopFailure, UnitRegisters, ioapic_requesters,
    prepare_device_table, sealed_invalidate, stop_unit, submit_with_completion,
};
use crate::dma_protection::{
    DmaAccess as PolicyAccess, DmaDomain, DmaMappingLease, DmaPermissions as PolicyPermissions,
    DomainIdAllocator, InvalidationCompletion, InvalidationRequest, PciDevice,
};
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{
    AMDVI_CONTROL_EVENT_LOG_ENABLE, AMDVI_REG_STATUS, AMDVI_STATUS_COMMAND_BUFFER_RUNNING,
    AMDVI_STATUS_EVENT_LOG_RUNNING, AmdViBasesVerified, AmdViCommandBuffer, AmdViCommandPage,
    AmdViCompletionWord, AmdViDeviceTable, AmdViEventLog, AmdViEventPage, AmdViUnitOwner,
    DeclaredUnit, DmaAccess, DmaPageTables, DmaPermissions, DmaTableFormat, IommuMmioWindow,
    IommuTablePage, PciFunction, claim_amdvi_unit, detach_amdvi_domain, drain_amdvi_dma_faults,
    enable_amdvi_unit_os_after_bases_verified, publish_and_verify_amdvi_bases,
    revoke_amdvi_bases_verified,
};
// The one driver this build runs behind the unit: each interface module
// provides the same items, and only one proof may be built at a time.
#[cfg(feature = "ahci-amdvi-smoke")]
use crate::ahci_iommu_smoke as driver;
#[cfg(feature = "nvme-amdvi-smoke")]
use crate::nvme_iommu_smoke as driver;
#[cfg(feature = "e1000e-amdvi-smoke")]
use crate::e1000e_smoke as driver;
#[cfg(any(feature = "usb-audio-amdvi-smoke", feature = "bluetooth-amdvi-smoke"))]
use crate::xhci_smoke::translated as driver;
#[cfg(feature = "wolfaudio-hda-amdvi-smoke")]
use crate::wolfaudio_hda_smoke::translated as driver;
pub(crate) use driver::{CLASS, NAME, TAG};
use driver::{
    COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, FRAMES, Frames, IOMMU_SLOT,
    PCI_COMMAND, READ_TARGET, REVOKED, ROLE_ACCESS,
};
use crate::pci::{self, PciAddress, config_snapshot};
use crate::pmm_frame_batch::FrameBatch;
use crate::qemu_pci_write::config_write_u16;
use crate::{pmm, serial};

const PAGE_BYTES: usize = 4096;
const PAGE: u64 = PAGE_BYTES as u64;
/// 256 GiB: above any RAM QEMU gives this proof, so an address the driver
/// used by mistake as physical could never alias a frame.
const IOVA_BASE: u64 = 0x0000_0040_0000_0000;
const IOVA_WIDTH: u8 = 48;
const PHYSICAL_WIDTH: u8 = 52;
const CANARY: u8 = 0x5a;
/// What a frame holds before a read that must not reach it.
const MARK: u8 = 0xee;
const AMDVI_CONTROL_COMMAND_BUFFER_ENABLE: u64 = 1 << 12;
/// Device table (two contiguous pages), four I/O page-table levels, the
/// command buffer, the completion word, the event log, the blocking
/// interrupt table and the canary.
const UNIT_FRAMES: usize = 11;
const UNIT_PAGES: usize = REGISTER_BYTES / PAGE_BYTES;

/// What ACPI discovery recorded after the EDU proof shut the unit down.
#[derive(Clone, Copy)]
struct Recorded {
    unit_base: u64,
    endpoint: TranslatedEndpoint,
    specials: Option<IvrsSpecialDevices>,
}

struct RecordSlot(UnsafeCell<Option<Recorded>>);
// SAFETY: written once and read once, both on the BSP, ordered by
// RECORDED (Release store after the write, Acquire load before the read);
// no other access exists.
unsafe impl Sync for RecordSlot {}
static RECORD: RecordSlot = RecordSlot(UnsafeCell::new(None));
static RECORDED: AtomicBool = AtomicBool::new(false);

/// ACPI discovery: the unit the EDU proof shut down, the IVRS resolution
/// of the controller and the IVRS special devices. Only the first
/// record counts.
pub fn record(unit_base: u64, endpoint: TranslatedEndpoint, specials: Option<IvrsSpecialDevices>) {
    if RECORDED.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: see RecordSlot; not yet published, so nothing reads it.
    unsafe {
        *RECORD.0.get() = Some(Recorded {
            unit_base,
            endpoint,
            specials,
        })
    };
    RECORDED.store(true, Ordering::Release);
}

fn recorded() -> Option<Recorded> {
    if !RECORDED.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: see RecordSlot; published, and never written again.
    unsafe { *RECORD.0.get() }
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_{TAG}_AMDVI_ERROR reason={reason}\n"));
    false
}

fn iova(role: usize) -> u64 {
    IOVA_BASE + role as u64 * PAGE
}

fn page_bytes(hhdm: u64, physical: u64) -> &'static mut [u8; PAGE_BYTES] {
    // SAFETY: the frame was allocated for this proof, is mapped by the
    // HHDM and is reached only through the one view built over it.
    unsafe { &mut *((hhdm + physical) as *mut [u8; PAGE_BYTES]) }
}

fn permissions(role: usize) -> (DmaPermissions, PolicyPermissions) {
    let (device_read, device_write) = ROLE_ACCESS[role];
    (
        DmaPermissions {
            device_read,
            device_write,
        },
        PolicyPermissions {
            device_read,
            device_write,
        },
    )
}

/// Ledger and I/O page tables must agree on every role and both
/// directions, and both must match the role's intended access.
fn agrees(
    domain: &DmaDomain<FRAMES>,
    tables: &DmaPageTables<'_>,
    policy: PciDevice,
    device: PciFunction,
    frames: &Frames,
    role: usize,
    mapped: bool,
) -> Result<(), &'static str> {
    let (read, write) = if mapped {
        ROLE_ACCESS[role]
    } else {
        (false, false)
    };
    for (access, policy_access, want) in [
        (DmaAccess::DeviceRead, PolicyAccess::DeviceRead, read),
        (DmaAccess::DeviceWrite, PolicyAccess::DeviceWrite, write),
    ] {
        let translated = tables
            .translate(device, iova(role), access)
            .map_err(|_| "translate_failed")?;
        let permitted = domain.permits_access(policy, iova(role), PAGE, policy_access);
        if translated != want.then_some(frames.phys[role]) || permitted != want {
            return Err("ledger_and_tables_disagree");
        }
    }
    Ok(())
}

/// The event-log records one drain found: DMA faults from the controller
/// at the probed page, DMA faults anywhere else, and other records.
#[derive(Clone, Copy, Default)]
struct Drained {
    at_probe: usize,
    elsewhere: usize,
    other: usize,
}

impl Drained {
    fn clean(self) -> bool {
        self.at_probe == 0 && self.elsewhere == 0 && self.other == 0
    }
}

/// Drain the owned unit's event log through the production producer.
/// A lost or truncated drain is an error: what is left is incomplete.
fn drain(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    window: &mut IommuMmioWindow<'_>,
    log: &mut AmdViEventLog<'_>,
    device: PciFunction,
    probe: u64,
) -> Result<Drained, &'static str> {
    let mut drained = Drained::default();
    let report = drain_amdvi_dma_faults(owner, bases, window, log, EVENT_LOG_RECORDS, |logged| {
        let fault = logged.fault();
        if logged.register_base() == owner.register_base()
            && fault.requester == device
            && fault.address & !(PAGE - 1) == probe
        {
            drained.at_probe += 1;
        } else {
            drained.elsewhere += 1;
        }
    })
    .map_err(|_| "event_log_drain")?;
    if report.overflowed || report.truncated {
        return Err("event_log_incomplete");
    }
    drained.other = report.other;
    Ok(drained)
}

/// The owner-gated state every sealed AMD-Vi producer checks, with the
/// unit's command buffer and completion word.
struct Sealed<'s, 'w, 'c> {
    owner: &'s AmdViUnitOwner,
    bases: &'s AmdViBasesVerified,
    window: &'s mut IommuMmioWindow<'w>,
    commands: &'s mut AmdViCommandBuffer<'c>,
    completion: &'s AmdViCompletionWord,
    completion_phys: u64,
}

impl Sealed<'_, '_, '_> {
    /// Apply one ledger request to the I/O page tables and complete it
    /// with sealed whole-domain invalidation evidence; a refused apply or
    /// invalidation is recorded failed, so the ledger keeps the range
    /// reserved and denies access.
    fn complete(
        &mut self,
        domain: &mut DmaDomain<FRAMES>,
        tables: &mut DmaPageTables<'_>,
        device_table: &AmdViDeviceTable<'_>,
        request: InvalidationRequest,
        name: &str,
    ) -> Option<InvalidationCompletion> {
        let Ok(applied) = tables.apply(request) else {
            let _ = domain.record_invalidation_failed(request);
            return None;
        };
        sealed_invalidate(
            domain,
            applied,
            device_table,
            self.owner,
            self.bases,
            self.window,
            self.commands,
            self.completion,
            self.completion_phys,
            name,
        )
    }

    /// Revoke one role's mapping; the completion must release exactly
    /// that role's frame.
    fn revoke(
        &mut self,
        domain: &mut DmaDomain<FRAMES>,
        tables: &mut DmaPageTables<'_>,
        device_table: &AmdViDeviceTable<'_>,
        lease: DmaMappingLease,
        physical: u64,
    ) -> Result<(), &'static str> {
        let request = domain.unmap(lease).map_err(|_| "ledger_unmap")?;
        match self.complete(domain, tables, device_table, request, "driver_revoke") {
            Some(InvalidationCompletion::Revoked(range)) => {
                if range.into_physical_range() == (physical, PAGE) {
                    Ok(())
                } else {
                    Err("revocation_record_mismatch")
                }
            }
            _ => Err("revocation_not_sealed"),
        }
    }

    fn drain(
        &mut self,
        log: &mut AmdViEventLog<'_>,
        device: PciFunction,
        probe: u64,
    ) -> Result<Drained, &'static str> {
        drain(self.owner, self.bases, self.window, log, device, probe)
    }
}

/// What the probes on the live queue showed.
#[derive(Default)]
struct Probes {
    bypass_status: u16,
    bypass: Drained,
    revoke_status: u16,
    revoke: Drained,
    publishes: usize,
    revocations: usize,
}

/// What may still be live if the proof stops early.
#[derive(Default)]
struct Live {
    bme_on: bool,
    controller_was_enabled: bool,
}

/// The sealed AMD-Vi lifecycle with the driver proof inside it. Returns
/// the driver's evidence and the probes, or why it stopped; `live` says
/// whether the controller may still master the bus. The caller keeps the
/// frames whenever this fails.
#[allow(clippy::too_many_arguments)]
fn translated(
    hhdm: u64,
    recorded: Recorded,
    window: &mut IommuMmioWindow<'_>,
    original: UnitRegisters,
    function: PciAddress,
    original_command: u16,
    frames: &mut Frames,
    unit_frames: &[u64; UNIT_FRAMES],
    live: &mut Live,
) -> Result<(driver::Evidence, Probes), &'static str> {
    let endpoint = recorded.endpoint;
    let device = PciFunction {
        segment: endpoint.segment(),
        bus: endpoint.bus(),
        device: endpoint.device(),
        function: endpoint.function(),
    };
    let policy = PciDevice {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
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
        blocking_irt_phys,
        canary,
    ] = *unit_frames;
    for frame in unit_frames {
        page_bytes(hhdm, *frame).fill(0);
    }
    if device_table_phys.checked_add(PAGE) != Some(device_table_next_phys) {
        return Err("device_table_not_contiguous");
    }
    let (exempt, exempt_count) = ioapic_requesters(&recorded.specials, device.segment, recorded.unit_base);
    if exempt_count == 0 {
        return Err("no_ivrs_ioapic_source");
    }
    let exempt = &exempt[..exempt_count];

    // SAFETY: the two device-table frames are physically contiguous, so
    // the HHDM maps them contiguously; every frame below is aligned,
    // zeroed and owned by this proof alone, each used through one view.
    let device_table_pages = unsafe {
        core::slice::from_raw_parts_mut((hhdm + device_table_phys) as *mut IommuTablePage, DEVICE_TABLE_PAGES)
    };
    let device_table_frames = [device_table_phys, device_table_next_phys];
    let mut device_table = AmdViDeviceTable::new(
        device_table_pages,
        &device_table_frames,
        device.segment,
        PHYSICAL_WIDTH,
    )
    .map_err(|_| "device_table_new")?;
    let table_phys = [l4_phys, l3_phys, l2_phys, l1_phys];
    // SAFETY: as above, four distinct page-table frames.
    let mut table_pages = unsafe {
        [
            &mut *((hhdm + l4_phys) as *mut IommuTablePage),
            &mut *((hhdm + l3_phys) as *mut IommuTablePage),
            &mut *((hhdm + l2_phys) as *mut IommuTablePage),
            &mut *((hhdm + l1_phys) as *mut IommuTablePage),
        ]
    };
    let mut tables = DmaPageTables::with_format(
        DmaTableFormat::AmdViMode4,
        device,
        &mut table_pages,
        &table_phys,
        PHYSICAL_WIDTH,
    )
    .map_err(|_| "page_tables_new")?;
    // The DTE allows both directions; each leaf narrows it to its role.
    let both = DmaPermissions {
        device_read: true,
        device_write: true,
    };
    // SAFETY: the frame is zeroed and owned; the OS only reads it, and
    // 512 four-byte IRTEs fill half of it.
    let blocking_irt = unsafe {
        core::slice::from_raw_parts((hhdm + blocking_irt_phys) as *const u32, AMDVI_BLOCKING_IRT_ENTRIES)
    };
    if !amdvi_blocking_irt_ok(blocking_irt) {
        return Err("blocking_irt_not_zero");
    }
    if !prepare_device_table(
        &mut device_table,
        device,
        tables.root_address(),
        both,
        blocking_irt,
        blocking_irt_phys,
        exempt,
        NAME,
    ) {
        return Err("device_table_prepare");
    }
    // SAFETY: owned, aligned ring and log frames.
    let command_page = unsafe { &mut *((hhdm + command_phys) as *mut AmdViCommandPage) };
    let mut commands = AmdViCommandBuffer::new(command_page, command_phys, device.segment, PHYSICAL_WIDTH, 0)
        .map_err(|_| "command_buffer_new")?;
    let event_page = unsafe { &mut *((hhdm + event_phys) as *mut AmdViEventPage) };
    let mut log = AmdViEventLog::new(event_page, event_phys, device.segment, PHYSICAL_WIDTH)
        .map_err(|_| "event_log_new")?;
    let completion = (hhdm + completion_phys) as *mut u64;
    // SAFETY: the completion frame is aligned and owned; the cell is a
    // repr(C, align(8)) u64 that only this proof and the unit write.
    let completion_word = unsafe { &*(completion as *const AmdViCompletionWord) };

    let unit = DeclaredUnit {
        segment: device.segment,
        register_base: recorded.unit_base,
        physical_address_width: PHYSICAL_WIDTH,
    };
    // The EDU proof released its claim after a verified shutdown, so the
    // unit can be owned again; if it could not, this refuses.
    let mut owner = claim_amdvi_unit(unit).map_err(|_| "claim_unit")?;
    let outcome = (|| {
        let bases = publish_and_verify_amdvi_bases(
            &mut owner,
            window,
            unit,
            device_table.register_value(),
            commands.register_value(),
            log.register_value(),
        )
        .map_err(|_| "bases_publish")?;
        enable_amdvi_unit_os_after_bases_verified(
            &mut owner,
            window,
            unit,
            AMDVI_CONTROL_COMMAND_BUFFER_ENABLE | AMDVI_CONTROL_EVENT_LOG_ENABLE,
            MAX_REGISTER_POLLS,
            bases,
        )
        .map_err(|_| "unit_enable")?;
        let running = window.read64(AMDVI_REG_STATUS).map_err(|_| "status_read")?;
        if running & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0 || running & AMDVI_STATUS_EVENT_LOG_RUNNING == 0 {
            return Err("unit_not_running");
        }
        serial::write_fmt(format_args!(
            "WOLFOS_{TAG}_AMDVI_UNIT base={:#x} device_table={device_table_phys:#x} root={l4_phys:#x} domain={DOMAIN_ID} reclaimed=1 enabled=1\n",
            recorded.unit_base,
        ));
        if !submit_with_completion(
            window,
            &mut commands,
            completion,
            completion_phys,
            COMPLETION_MARKER,
            "driver_invalidate_device_table",
            |commands, head| commands.invalidate_device_table_entry(device, head),
        ) {
            return Err("device_table_invalidation");
        }

        let mut seal = Sealed {
            owner: &owner,
            bases: &bases,
            window,
            commands: &mut commands,
            completion: completion_word,
            completion_phys,
        };
        // ADR-0141/0156: the domain id outlives the domain and returns
        // only with detach evidence.
        let mut ids = DomainIdAllocator::<1>::new(recorded.unit_base, DOMAIN_ID).map_err(|_| "domain_ids_new")?;
        let lease = ids.allocate().map_err(|_| "domain_id_lease")?;
        let mut domain =
            DmaDomain::<FRAMES>::new(&endpoint, lease, IOVA_WIDTH).map_err(|_| "ledger_new")?;
        let mut leases: [Option<DmaMappingLease>; FRAMES] = [None; FRAMES];
        let mut probes = Probes::default();

        // Publish every frame: ledger, then its leaf, then the sealed
        // whole-domain invalidation that alone lets the ledger record it.
        for role in 0..FRAMES {
            let (_, ledger) = permissions(role);
            let (lease, request) = domain
                .map(iova(role), frames.phys[role], PAGE, ledger)
                .map_err(|_| "ledger_map")?;
            leases[role] = Some(lease);
            if seal.complete(&mut domain, &mut tables, &device_table, request, "driver_publish")
                != Some(InvalidationCompletion::Published)
            {
                return Err("publish_not_sealed");
            }
            probes.publishes += 1;
        }
        for role in 0..FRAMES {
            agrees(&domain, &tables, policy, device, frames, role, true)?;
            frames.dma[role] = iova(role);
        }
        // The canary is real RAM the domain never maps.
        for access in [DmaAccess::DeviceRead, DmaAccess::DeviceWrite] {
            if tables
                .translate(device, canary, access)
                .map_err(|_| "translate_failed")?
                .is_some()
            {
                return Err("canary_translatable");
            }
        }
        page_bytes(hhdm, canary).fill(CANARY);
        if !seal.drain(&mut log, device, 0)?.clean() {
            return Err("event_before_io");
        }

        live.bme_on = true;
        config_write_u16(
            function,
            PCI_COMMAND,
            original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
        );
        let evidence = driver::run(&*frames, &mut live.controller_was_enabled, |io, frames| {
            if !seal.drain(&mut log, device, 0)?.clean() {
                return Err("event_during_translated_io");
            }
            let status = seal.window.read64(AMDVI_REG_STATUS).map_err(|_| "status_read")?;
            if status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0 {
                return Err("unit_stopped_during_io");
            }

            // A read aimed straight at physical RAM, as a driver or device
            // ignoring the domain would: nothing may land there.
            probes.bypass_status = io.read(canary)?;
            probes.bypass = seal.drain(&mut log, device, canary)?;
            if probes.bypass.elsewhere != 0 || probes.bypass.other != 0 {
                return Err("bypass_unexpected_event");
            }
            if page_bytes(hhdm, canary).iter().any(|byte| *byte != CANARY) {
                return Err("canary_written");
            }
            frames.page(READ_TARGET).fill(MARK);
            if io.read(frames.dma[READ_TARGET])? != 0 {
                return Err("controller_failed_after_bypass");
            }
            driver::check_read(frames, READ_TARGET).map_err(|_| "read_after_bypass_mismatch")?;

            // Revoke one read target through the ledger; its old address
            // must stop working.
            let lease = leases[REVOKED].take().ok_or("role_not_mapped")?;
            seal.revoke(&mut domain, &mut tables, &device_table, lease, frames.phys[REVOKED])?;
            probes.revocations += 1;
            agrees(&domain, &tables, policy, device, frames, REVOKED, false)?;
            frames.page(REVOKED).fill(MARK);
            probes.revoke_status = io.read(iova(REVOKED))?;
            probes.revoke = seal.drain(&mut log, device, iova(REVOKED))?;
            if probes.revoke.elsewhere != 0 || probes.revoke.other != 0 {
                return Err("revoke_unexpected_event");
            }
            if frames.page(REVOKED).iter().any(|byte| *byte != MARK) {
                return Err("revoked_frame_written");
            }
            Ok(())
        })?;

        // Stop the device before tearing down its translations.
        if !driver::quiesce(function, original_command) {
            return Err("controller_not_quiesced");
        }
        live.bme_on = false;
        if !seal.drain(&mut log, device, 0)?.clean() {
            return Err("event_during_shutdown");
        }
        for role in 0..FRAMES {
            if let Some(lease) = leases[role].take() {
                seal.revoke(&mut domain, &mut tables, &device_table, lease, frames.phys[role])?;
                probes.revocations += 1;
            }
            agrees(&domain, &tables, policy, device, frames, role, false)?;
            frames.dma[role] = frames.phys[role];
        }

        // ADR-0156: the id goes back only with the detach evidence.
        let retired = domain.retire().map_err(|_| "ledger_retire")?;
        let target = retired.detach_target();
        let detached = detach_amdvi_domain(
            seal.owner,
            seal.bases,
            seal.window,
            seal.commands,
            seal.completion,
            seal.completion_phys,
            &mut device_table,
            target,
            tables.root_address(),
            MAX_REGISTER_POLLS,
        )
        .map_err(|_| "detach")?;
        if !device_table.is_blocked(device) {
            return Err("detach_not_blocking");
        }
        let receipt = ids.release(retired, detached).map_err(|_| "domain_id_release")?;
        if receipt.target() != target {
            return Err("released_another_retirement");
        }
        // The one id is free again only now.
        if !ids.allocate().is_ok_and(|reused| reused.domain_id() == DOMAIN_ID) {
            return Err("domain_id_not_reusable");
        }
        Ok((evidence, probes))
    })();

    // Recovery, whatever happened: the device stops mastering first, and
    // the unit is stopped only once it no longer can.
    if live.bme_on && driver::quiesce(function, original_command) {
        live.bme_on = false;
    }
    revoke_amdvi_bases_verified(&mut owner);
    if live.bme_on {
        return Err("controller_not_quiesced");
    }
    let (evidence, probes) = outcome?;
    match stop_unit(&mut owner, window, unit, original.snapshot) {
        Ok(base) if base == recorded.unit_base => Ok((evidence, probes)),
        Ok(_) => Err("shutdown_wrong_unit"),
        Err(StopFailure::Restore) => Err("unit_restore"),
        Err(StopFailure::Shutdown(_)) => Err("unit_shutdown_verify"),
    }
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(recorded) = recorded() else {
        return fail("no_recorded_unit");
    };
    let endpoint = recorded.endpoint;
    let Some(function) = pci::qemu_single_class_on_bus0(CLASS) else {
        serial::write_fmt(format_args!("WOLFOS_{TAG}_AMDVI_ERROR reason=no_single_{NAME}_function\n"));
        return false;
    };
    if endpoint.segment() != 0
        || (function.bus, function.device, function.function)
            != (endpoint.bus(), endpoint.device(), endpoint.function())
        || endpoint.unit_base() != recorded.unit_base
    {
        serial::write_fmt(format_args!(
            "WOLFOS_{TAG}_AMDVI_ERROR reason={NAME}_function_not_the_resolved_one\n"
        ));
        return false;
    }
    let config = config_snapshot(function);
    let original_command = u16::from_le_bytes([config[4], config[5]]);
    // Firmware may have left the controller mastering the bus; stop it and
    // every other bus master before the unit is touched.
    config_write_u16(function, PCI_COMMAND, original_command & !COMMAND_BUS_MASTER);
    let others = match pci::qemu_quiesce_other_bus_masters(function) {
        Ok(count) => count,
        Err(reason) => return fail(reason),
    };
    let (registers, count) = match driver::register_pages(&config) {
        Ok(pages) => pages,
        Err(reason) => return fail(reason),
    };
    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return fail("invalid_cr3_or_hhdm");
    };
    // The device's register pages, then the unit's three.
    let mut all = [(0u64, 0u64); 4 + UNIT_PAGES];
    all[..count].copy_from_slice(&registers[..count]);
    for page in 0..UNIT_PAGES {
        all[count + page] = (
            IOMMU_SLOT + (page * PAGE_BYTES) as u64,
            recorded.unit_base + (page * PAGE_BYTES) as u64,
        );
    }
    let pages = &all[..count + UNIT_PAGES];
    for (index, (slot, base)) in pages.iter().copied().enumerate() {
        if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, slot, base) {
            for (slot, base) in pages[..index].iter().copied() {
                let _ = unmap_device_page(&mut mapper, slot, base);
            }
            return fail(reason);
        }
    }
    let unmap_all = |mapper: &mut OffsetPageTable<'_>| {
        pages.iter().rev().fold(true, |ok, (slot, base)| {
            unmap_device_page(mapper, *slot, *base) & ok
        })
    };
    // SAFETY: IOMMU_SLOT now maps exactly the unit's three register pages,
    // UC and supervisor-only, with no other alias; the window bounds every
    // access.
    let window = unsafe {
        IommuMmioWindow::from_mapped(
            NonNull::new_unchecked(IOMMU_SLOT as *mut u8),
            recorded.unit_base,
            REGISTER_BYTES,
        )
    };
    let Ok(mut window) = window else {
        unmap_all(&mut mapper);
        return fail("iommu_window");
    };
    let Some(original) = UnitRegisters::read(&mut window).filter(UnitRegisters::idle) else {
        unmap_all(&mut mapper);
        return fail("unit_not_idle_after_edu_proof");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_{TAG}_AMDVI_BEGIN bdf={:02x}:{:02x}.{} unit={:#x} efr={:#x} control={:#x} status={:#x} idle=1 iova_base={IOVA_BASE:#x} other_bus_masters_stopped={others}\n",
        function.bus,
        function.device,
        function.function,
        recorded.unit_base,
        original.extended_features,
        original.snapshot.control,
        original.status,
    ));

    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        unmap_all(&mut mapper);
        return fail("frame_allocation_failed");
    };
    let mut source = PmmFrames;
    let unit_frames = match FrameBatch::<_, UNIT_FRAMES>::acquire(&mut source) {
        Ok(batch) => batch,
        Err(_) => {
            let released = frames.release();
            unmap_all(&mut mapper);
            return fail(if released { "unit_frames" } else { "unit_frames_and_release" });
        }
    };
    // From here the unit may see these frames: they are returned only
    // once the unit and the controller are proven quiet.
    let unit_frames = ManuallyDrop::new(unit_frames);
    let mut live = Live::default();
    let outcome = translated(
        hhdm,
        recorded,
        &mut window,
        original,
        function,
        original_command,
        &mut frames,
        unit_frames.frames(),
        &mut live,
    );
    let (evidence, probes) = match outcome {
        Ok(result) => result,
        Err(reason) => {
            serial::write_fmt(format_args!(
                "WOLFOS_{TAG}_AMDVI_FRAMES_KEPT driver={FRAMES} unit={UNIT_FRAMES} bus_master_left={}\n",
                u8::from(live.bme_on),
            ));
            return fail(reason);
        }
    };
    let canary = unit_frames.frames()[UNIT_FRAMES - 1];
    let released = ManuallyDrop::into_inner(unit_frames).close();
    let returned = released.released == UNIT_FRAMES
        && released.failed == 0
        && frames.release()
        && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_all(&mut mapper);
    if !returned {
        return fail("frames_not_returned");
    }
    if !unmapped {
        return fail("unmap_failed");
    }
    let (read_only, write_only, read_write) =
        ROLE_ACCESS
            .iter()
            .fold((0, 0, 0), |(r, w, rw), access| match access {
                (true, false) => (r + 1, w, rw),
                (false, true) => (r, w + 1, rw),
                _ => (r, w, rw + 1),
            });
    driver::report(&evidence, live.controller_was_enabled, (read_only, write_only, read_write));
    serial::write_fmt(format_args!(
        "WOLFOS_{TAG}_AMDVI_OK bdf={:02x}:{:02x}.{} unit={:#x} domain={DOMAIN_ID} canary={canary:#x} bypass_status={:#x} bypass_events={} canary_intact=1 read_after_bypass=1 revoked_iova={:#x} revoke_status={:#x} revoke_events={} revoked_frame_intact=1 sealed_publishes={} sealed_revocations={} detached=1 id_released=1 unit_shutdown_verified=1 bus_master_left=0 frames_returned=1 unmapped=1\n",
        function.bus,
        function.device,
        function.function,
        recorded.unit_base,
        probes.bypass_status,
        probes.bypass.at_probe,
        iova(REVOKED),
        probes.revoke_status,
        probes.revoke.at_probe,
        probes.publishes,
        probes.revocations,
    ));
    true
}
