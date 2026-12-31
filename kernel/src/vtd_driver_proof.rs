//! QEMU proof: a native storage driver core running behind an Intel VT-d
//! domain, with every controller access translated and checked (ADR-0200,
//! ADR-0395). One driver is built per flavor: NVMe (`nvme_iommu_smoke`) or
//! AHCI (`ahci_iommu_smoke`); each provides its frames, the least access
//! each frame role needs, its register pages, its driver proof and the one
//! read the probes issue. Everything else is shared.
//!
//! ACPI discovery records the single DMAR remapping unit, confirms that
//! the controller is in its scope and records the DMAR resolution of that
//! function (`acpi_tables::TranslatedEndpoint`). After the APs park, the BSP
//! (interrupts off) stops every bus master on bus 0 and builds, all through
//! the sealed API (ADR-0200): a domain id leased from a `DomainIdAllocator`,
//! a `DmaDomain` bound to the resolved endpoint, second-level tables over
//! `PinnedTableFrames` pinned for that domain, a context entry for the
//! controller only and a legacy-mode root table. Each of the driver's
//! frames is mapped at its own I/O virtual address far above RAM, with the
//! least access its role needs. The ledger (`dma_protection::DmaDomain`)
//! records a mapping only on invalidation evidence produced by the unit,
//! never on the smoke's own word, and every translation is checked against
//! it.
//!
//! The unit is claimed once (`claim_vtd_unit`); its root table is published
//! and read back (`publish_and_verify_vtd_root_table`), and translation goes
//! on only with that token. Before interrupt remapping exists, each frame is
//! published through the register IOTLB producer. Before the controller may
//! master the bus, the driver binding gate reads its isolation evidence back
//! from the unit (`vtd_isolation_probe`): with translation alone, interrupt
//! remapping must be the one missing property. Translation then goes off,
//! interrupt remapping comes on through `enable_vtd_interrupt_remapping`
//! (an empty table, so every remappable interrupt is refused; queued
//! invalidation on), translation comes back under it, every property must
//! hold and `permits_dma` must be true. Remapping stays on for the whole
//! run, and from then on every IOTLB invalidation, including each
//! revocation and the domain detach, is queued and completed by a wait:
//! VT-d forbids register-based invalidation then.
//!
//! With translation on, the unchanged driver proof runs on those addresses.
//! No fault may be recorded. Then, with the controller still running:
//!
//! - a read aimed at the physical address of a canary frame the domain does
//!   not map is faulted by the remapping unit with the controller's
//!   source-id, that address and a write reason, and the canary is
//!   untouched; the controller still completes a normal read afterwards;
//! - one read target is revoked (policy unmap, page-table unmap, domain
//!   IOTLB invalidation), and a read to its old address faults the same way
//!   while the frame keeps its marker bytes.
//!
//! The controller is stopped, bus mastering cleared, every mapping revoked
//! and invalidated, translation turned off, and all frames and table pages
//! returned before success is reported. Frames are kept, not freed,
//! whenever the device or the unit could not be proven quiet.
//!
//! Proof flavor only: `driver_security::native_binding_available` stays
//! false and no production DMA path is enabled.

use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::structures::paging::OffsetPageTable;

use crate::acpi_tables::TranslatedEndpoint;
use crate::dma_protection::{
    DmaDomain, DmaPermissions, DomainIdAllocator, InvalidationCompletion,
};
use crate::driver_security::{DmaIsolationEvidence, PciLocation};
use crate::driver_security::vtd_isolation::KernelDomain;
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{
    DeclaredUnit, DmaAccess, DmaPageTables, DmaTableFormat, IommuMmioWindow, PciFunction, PinnedTableFrames,
    VTD_REG_GSTS, VTD_REG_RTADDR, VtdContextTable, VtdIrFrames, VtdRootTable, claim_vtd_unit,
    detach_vtd_domain_queued, disable_vtd_interrupt_remapping, disable_vtd_translation_under_ir,
    enable_vtd_interrupt_remapping, enable_vtd_translation_under_ir, enable_vtd_unit_os_after_root_verified,
    publish_and_verify_vtd_root_table, verify_vtd_unit_shutdown,
};
// The one driver this build runs behind the unit: each proof module
// provides the same items, and only one proof may be built at a time.
#[cfg(ahci_translated)]
use crate::ahci_iommu_smoke as driver;
#[cfg(nvme_translated)]
use crate::nvme_iommu_smoke as driver;
#[cfg(any(feature = "e1000e-iommu-smoke", feature = "e1000e-desktop-smoke"))]
use crate::e1000e_smoke as driver;
#[cfg(any(feature = "usb-audio-iommu-smoke", feature = "bluetooth-iommu-smoke"))]
use crate::xhci_smoke::translated as driver;
#[cfg(any(feature = "wolfaudio-hda-iommu-smoke", feature = "wolfaudio-desktop-smoke"))]
use crate::wolfaudio_hda_smoke::translated as driver;
pub(crate) use driver::{CLASS, NAME, TAG};
use driver::{
    COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, FRAMES, Frames, IOMMU_SLOT,
    PCI_COMMAND, READ_TARGET, REVOKED, ROLE_ACCESS,
};
use crate::pci::{self, PciAddress, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::vtd_ir_layout::{GSTS_IRES, GSTS_QIES, GSTS_TES, REG_IQA};
use crate::vtd_isolation_probe as probe;
pub(crate) use crate::vtd_unit::PAGE_BYTES;
use crate::vtd_unit::{
    CANARY, Described, GSTS_ROOT_TABLE_POINTER, IOVA_WIDTH, MARK, MAX_POLLS, Mapped, PAGE, REASON_WRITE,
    SECOND_LEVEL_PAGES, Seal, Unitregs, agrees, complete, context_of, describe, flush, page_bytes, refused, revoke, source_id,
    table_page,
};
use crate::{pmm, serial};

const DOMAIN: u16 = 1;
/// 256 GiB: above any RAM QEMU gives this proof, so an address the driver
/// used by mistake as physical could never alias a frame.
const IOVA_BASE: u64 = 0x0000_0040_0000_0000;

const UNIT_SET: u64 = 1 << 63;
static UNIT_BASE: AtomicU64 = AtomicU64::new(0);
/// width | segment << 8 | bus << 24 | device << 32 | function << 40 |
/// explicit scope << 48 | set << 63.
static UNIT_INFO: AtomicU64 = AtomicU64::new(0);

/// ACPI discovery: the single DMAR unit and whether the controller was
/// named in its device scope (otherwise the unit includes all devices).
pub fn record_unit(
    register_base: u64,
    physical_width: u8,
    segment: u16,
    function: PciAddress,
    explicit_scope: bool,
) {
    UNIT_BASE.store(register_base, Ordering::Release);
    UNIT_INFO.store(
        UNIT_SET
            | u64::from(physical_width)
            | u64::from(segment) << 8
            | u64::from(function.bus) << 24
            | u64::from(function.device) << 32
            | u64::from(function.function) << 40
            | u64::from(explicit_scope) << 48,
        Ordering::Release,
    );
}

/// The DMAR resolution of the controller (ADR-0143), recorded once on
/// the BSP during ACPI discovery, before any AP runs, and read once on the
/// BSP by [`verify`].
struct EndpointSlot(UnsafeCell<Option<TranslatedEndpoint>>);
// SAFETY: written once and read once, both on the BSP, ordered by
// ENDPOINT_SET (Release store after the write, Acquire load before the
// read); no other access exists.
unsafe impl Sync for EndpointSlot {}
static ENDPOINT: EndpointSlot = EndpointSlot(UnsafeCell::new(None));
static ENDPOINT_SET: AtomicBool = AtomicBool::new(false);

/// ACPI discovery: the endpoint the DMAR resolution assigns to the
/// controller. Only the first record counts.
pub fn record_endpoint(endpoint: TranslatedEndpoint) {
    if ENDPOINT_SET.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: see EndpointSlot; not yet published, so nothing reads it.
    unsafe { *ENDPOINT.0.get() = Some(endpoint) };
    ENDPOINT_SET.store(true, Ordering::Release);
}

fn recorded_endpoint() -> Option<TranslatedEndpoint> {
    if !ENDPOINT_SET.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: see EndpointSlot; published, and never written again.
    unsafe { *ENDPOINT.0.get() }
}

#[derive(Clone, Copy)]
struct Unit {
    base: u64,
    width: u8,
    device: PciFunction,
    explicit_scope: bool,
}

fn recorded_unit() -> Option<Unit> {
    let info = UNIT_INFO.load(Ordering::Acquire);
    if info & UNIT_SET == 0 {
        return None;
    }
    Some(Unit {
        base: UNIT_BASE.load(Ordering::Acquire),
        width: info as u8,
        device: PciFunction {
            segment: (info >> 8) as u16,
            bus: (info >> 24) as u8,
            device: (info >> 32) as u8,
            function: (info >> 40) as u8,
        },
        explicit_scope: (info >> 48) & 1 != 0,
    })
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_{}_IOMMU_ERROR reason={}\n", TAG, reason));
    false
}

fn iova(role: usize) -> u64 {
    IOVA_BASE + role as u64 * PAGE
}

/// What the faults on the live queue showed.
#[derive(Default)]
struct Probes {
    bypass_status: u16,
    bypass_overflow: bool,
    revoke_status: u16,
    revoke_overflow: bool,
    /// Live isolation evidence before the unit is set up, while the
    /// domain is attached and translating, and after translation is off.
    isolation: [Option<DmaIsolationEvidence>; 4],
}

/// What the binding gate must see at each point: nothing before; table,
/// unit, group, domain and mappings while translating, with interrupt
/// remapping the one missing property; every property once interrupt
/// remapping is on as well; and neither a translating unit, interrupt
/// remapping nor an attached domain after.
const ISOLATION_BEFORE: [bool; 6] = [false; 6];
const ISOLATION_LIVE: [bool; 6] = [true, true, false, true, true, true];
const ISOLATION_GATE: [bool; 6] = [true; 6];
/// What may still be live if the proof stops early.
#[derive(Default)]
struct Live {
    te_on: bool,
    bme_on: bool,
    ir_on: bool,
    controller_was_enabled: bool,
}

/// The sealed lifecycle (ADR-0200), with the driver proof inside it:
/// claim the unit, publish the root table, map and publish each frame
/// through the register producer with translation on (interrupt
/// remapping the one missing property), translation off, interrupt
/// remapping on, translation on under it (every property holds), the
/// driver proof and probes with revocations through the queued producer,
/// then revoke the rest, retire and detach the domain, release its id,
/// translation and remapping off, and the second-level frames returned
/// only with the release receipt.
#[allow(clippy::too_many_arguments)]
fn translated(
    hhdm: u64,
    unit_info: Unit,
    endpoint: TranslatedEndpoint,
    unit: &mut Unitregs<'_>,
    function: PciAddress,
    original_command: u16,
    frames: &mut Frames,
    root_phys: u64,
    context_phys: u64,
    canary: u64,
    live: &mut Live,
) -> Result<(driver::Evidence, Probes), &'static str> {
    let device = unit_info.device;
    let mapped = Mapped { phys: frames.phys, base: IOVA_BASE, access: ROLE_ACCESS };
    if endpoint.unit_base() != unit_info.base
        || (endpoint.segment(), endpoint.bus(), endpoint.device(), endpoint.function())
            != (device.segment, device.bus, device.device, device.function)
    {
        return Err("endpoint_not_the_recorded_unit");
    }
    let declared = DeclaredUnit {
        segment: device.segment,
        register_base: unit_info.base,
        physical_address_width: unit_info.width,
    };

    // ADR-0141/0143/0172: the domain is bound to the unit the DMAR
    // resolution assigns to the controller, and exists before its
    // tables, whose frames are pinned for it.
    let mut ids =
        DomainIdAllocator::<1>::new(unit_info.base, DOMAIN).map_err(|_| "domain_ids_new")?;
    let lease = ids.allocate().map_err(|_| "domain_id_lease")?;
    let mut domain =
        DmaDomain::<FRAMES>::new(&endpoint, lease, IOVA_WIDTH).map_err(|_| "ledger_new")?;
    let mut second_level =
        PinnedTableFrames::<SECOND_LEVEL_PAGES>::acquire(&mut pmm::KernelFrames, domain.detach_target())
            .map_err(|_| "second_level_frames")?;
    let sl = *second_level.physical();
    let tables_phys: [u64; 2 + SECOND_LEVEL_PAGES] =
        core::array::from_fn(|index| match index {
            0 => root_phys,
            1 => context_phys,
            _ => sl[index - 2],
        });
    let mut pages = second_level.pages_mut();
    let mut tables =
        DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, device, &mut pages, unit_info.width)
            .map_err(|_| "page_tables_new")?;
    if tables.pinned_for() != Some(domain.detach_target()) {
        return Err("page_tables_not_pinned_for_domain");
    }
    let mut context = VtdContextTable::new(
        table_page(hhdm, context_phys),
        context_phys,
        device.segment,
        unit_info.width,
    )
    .map_err(|_| "context_table_new")?;
    context
        .install_second_level(device, DOMAIN, tables.root_address())
        .map_err(|_| "context_entry")?;
    let mut root = VtdRootTable::new(
        table_page(hhdm, root_phys),
        root_phys,
        device.segment,
        unit_info.width,
    )
    .map_err(|_| "root_table_new")?;
    root.install_context_table(device.bus, &context)
        .map_err(|_| "root_entry")?;
    if !root.contains_context_table(device.bus, context_phys)
        || !context.contains_second_level(device, DOMAIN, tables.root_address())
    {
        return Err("table_readback");
    }

    let status = unit.r32(VTD_REG_GSTS)?;
    if status & (GSTS_TES | GSTS_ROOT_TABLE_POINTER | GSTS_QIES | GSTS_IRES) != 0 {
        return Err("unit_already_active");
    }
    let observe = |unit: &mut Unitregs<'_>, kernel| -> Result<_, &'static str> {
        Ok(Some(probe::observe(
            unit.r32(VTD_REG_GSTS)?,
            unit.r64(VTD_REG_RTADDR)?,
            unit_info.width,
            hhdm,
            &tables_phys,
            PciLocation {
                segment: device.segment,
                bus: device.bus,
                device: device.device,
                function: device.function,
            },
            kernel,
        )))
    };
    let kernel_domain = KernelDomain {
        domain_id: DOMAIN,
        root: tables.root_address(),
        address_width_code: 2,
        mappings_validated: true,
    };
    let mut probes = Probes::default();
    probes.isolation[0] = observe(unit, None)?;
    if probes.isolation[0].map(DmaIsolationEvidence::flags) != Some(ISOLATION_BEFORE) {
        return Err("isolation_evidence_before_setup");
    }
    if !unit.clean()? {
        return Err("fault_pending_before_setup");
    }

    // Exclusive owner for the whole proof; if the proof stops with the
    // root possibly live, dropping it poisons the unit (never
    // re-claimable). Sealed publication: RTADDR, SRTP, RTPS, readback and
    // a global context-cache invalidation to completion.
    let mut owner = claim_vtd_unit(declared).map_err(refused("claim_unit"))?;
    let root_token = publish_and_verify_vtd_root_table(&mut owner, unit, declared, root_phys, MAX_POLLS)
        .map_err(refused("root_publish"))?;
    let mut contexts = [(device.bus, context)];
    let mut seal = Seal {
        owner,
        declared,
        root: root_token,
        root_table: &root,
        contexts: &mut contexts,
        ir: None,
    };
    let mut leases = [None; FRAMES];

    let attempt = (|| {
        // Publish every frame: ledger first, then its page-table entry,
        // then the register producer's flush. Translation goes on with the
        // first publish, before its flush.
        for role in 0..FRAMES {
            let (device_read, device_write) = ROLE_ACCESS[role];
            let (lease, publish) = domain
                .map(iova(role), frames.phys[role], PAGE, DmaPermissions { device_read, device_write })
                .map_err(|_| "ledger_map")?;
            leases[role] = Some(lease);
            let te_on = &mut live.te_on;
            let outcome = complete(&mut domain, publish, &mut tables, |applied| {
                if role == 0 {
                    *te_on = true;
                    enable_vtd_unit_os_after_root_verified(
                        &mut seal.owner,
                        unit,
                        seal.declared,
                        MAX_POLLS,
                        seal.root,
                    )
                    .map_err(refused("translation_on"))?;
                }
                flush(unit, &mut seal, applied)
            })?;
            if outcome != InvalidationCompletion::Published {
                return Err("publish_record_mismatch");
            }
        }
        for role in 0..FRAMES {
            agrees(&domain, &tables, device, &mapped, role, true)?;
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

        // Every mapping agreed with the ledger above, so the kernel vouches
        // for its own domain; the evidence must come from what the unit
        // walks. Interrupt remapping is the one missing property.
        probes.isolation[1] = observe(unit, Some(kernel_domain))?;
        if probes.isolation[1].map(DmaIsolationEvidence::flags) != Some(ISOLATION_LIVE) {
            return Err("isolation_evidence_while_translating");
        }

        // The sealed IR producer enables only with translation off, so
        // translation goes off, interrupt remapping goes on (an empty
        // table: every remappable interrupt is refused, one global
        // interrupt-entry invalidation queued), and translation goes back
        // on under it. The published mappings are unchanged throughout.
        unit.translation_off_before_ir()?;
        live.te_on = false;
        let ir = enable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("ir_enable"))?;
        live.ir_on = true;
        unit.iec_queued += 1;
        live.te_on = true;
        enable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_on_under_ir"))?;
        seal.ir = Some(ir);
        if !unit.clean()? {
            return Err("fault_after_remapping_enable");
        }

        // The point a loader would bind: translation live and interrupts
        // remapped. Every property must now hold, read from the unit.
        probes.isolation[2] = observe(unit, Some(kernel_domain))?;
        if probes.isolation[2].map(DmaIsolationEvidence::flags) != Some(ISOLATION_GATE)
            || !probes.isolation[2].is_some_and(DmaIsolationEvidence::permits_dma)
        {
            return Err("isolation_evidence_at_the_gate");
        }

        live.bme_on = true;
        config_write_u16(
            function,
            PCI_COMMAND,
            original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
        );
        let evidence = driver::run(
            &*frames,
            &mut live.controller_was_enabled,
            |io, frames| {
                if !unit.clean()? {
                    return Err("fault_during_translated_io");
                }
                if unit.r32(VTD_REG_GSTS)? & (GSTS_TES | GSTS_QIES | GSTS_IRES)
                    != GSTS_TES | GSTS_QIES | GSTS_IRES
                {
                    return Err("remapping_not_on_during_io");
                }

                // A read aimed straight at physical RAM, as a driver or
                // device ignoring the domain would: the unit must refuse
                // the write.
                probes.bypass_status = io.read(canary)?;
                let fault = unit.take_fault()?;
                if !fault.is_denied_write(canary, device) {
                    serial::write_fmt(format_args!(
                        "WOLFOS_{}_IOMMU_FAULT_MISMATCH probe=bypass address={:#x} sid={:#x} reason={} read={}\n",
                        TAG,
                        fault.address,
                        fault.source_id,
                        fault.reason,
                        u8::from(fault.read),
                    ));
                    return Err("bypass_fault_mismatch");
                }
                probes.bypass_overflow = fault.overflow;
                if page_bytes(hhdm, canary).iter().any(|byte| *byte != CANARY) {
                    return Err("canary_written");
                }
                frames.page(READ_TARGET).fill(MARK);
                if io.read(frames.dma[READ_TARGET])? != 0 {
                    return Err("controller_failed_after_fault");
                }
                driver::check_read(frames, READ_TARGET).map_err(|_| "read_after_fault_mismatch")?;

                // Revoke one read target through the queued producer; its
                // old address must stop working.
                revoke(&mut domain, &mut tables, &mut leases, &mapped, REVOKED, |applied| flush(unit, &mut seal, applied))?;
                agrees(&domain, &tables, device, &mapped, REVOKED, false)?;
                frames.page(REVOKED).fill(MARK);
                probes.revoke_status = io.read(iova(REVOKED))?;
                let fault = unit.take_fault()?;
                if !fault.is_denied_write(iova(REVOKED), device) {
                    serial::write_fmt(format_args!(
                        "WOLFOS_{}_IOMMU_FAULT_MISMATCH probe=revoked address={:#x} sid={:#x} reason={} read={}\n",
                        TAG,
                        fault.address,
                        fault.source_id,
                        fault.reason,
                        u8::from(fault.read),
                    ));
                    return Err("revoked_fault_mismatch");
                }
                probes.revoke_overflow = fault.overflow;
                if frames.page(REVOKED).iter().any(|byte| *byte != MARK) {
                    return Err("revoked_frame_written");
                }
                Ok(())
            },
        )?;

        // Stop the device before tearing down its translations.
        if !driver::quiesce(function, original_command) {
            return Err("controller_not_quiesced");
        }
        live.bme_on = false;
        if !unit.clean()? {
            return Err("fault_during_shutdown");
        }
        for role in 0..FRAMES {
            if leases[role].is_some() {
                revoke(&mut domain, &mut tables, &mut leases, &mapped, role, |applied| flush(unit, &mut seal, applied))?;
            }
            agrees(&domain, &tables, device, &mapped, role, false)?;
            frames.dma[role] = frames.phys[role];
        }

        // ADR-0156: the id goes back only with the detach evidence.
        let Some(ir) = seal.ir else {
            return Err("ir_token_missing");
        };
        let retired = domain.retire().map_err(|_| "ledger_retire")?;
        let detached = detach_vtd_domain_queued(
            &mut seal.owner,
            unit,
            declared,
            &seal.root,
            &ir,
            seal.root_table,
            context_of(seal.contexts, device.bus)?,
            retired.detach_target(),
            tables.root_address(),
            MAX_POLLS,
        )
        .map_err(refused("detach"))?;
        if !detached.queued() || !context_of(seal.contexts, device.bus)?.is_absent(device) {
            return Err("detach_not_proven");
        }
        let receipt = ids.release(retired, detached).map_err(|_| "domain_id_release")?;

        live.te_on = false;
        disable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_off_under_ir"))?;
        disable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("ir_disable"))?;
        live.ir_on = false;
        seal.ir = None;
        unit.iqa_latched = unit.r64(REG_IQA)? == ir.iqa();
        if !unit.clean()? {
            return Err("fault_after_remapping_disable");
        }
        probes.isolation[3] = observe(unit, None)?;
        if probes.isolation[3].is_none_or(|after| {
            let [_, unit_on, ir, group, attached, mappings] = after.flags();
            unit_on || ir || group || attached || mappings || after.permits_dma()
        }) {
            return Err("isolation_evidence_after_teardown");
        }
        verify_vtd_unit_shutdown(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("root_shutdown"))?;
        if seal.owner.root_may_be_live() {
            return Err("root_still_live");
        }

        Ok((evidence, receipt))
    })();

    // Recovery, whatever happened: the device stops mastering first, then
    // translation and remapping go off through the owner. Memory the device
    // or the unit might still reach is kept by the caller, never freed.
    if live.bme_on && driver::quiesce(function, original_command) {
        live.bme_on = false;
    }
    if !live.bme_on {
        if let Some(ir) = seal.ir.take() {
            if live.te_on
                && disable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
                    .is_ok()
            {
                live.te_on = false;
            }
            if !live.te_on && disable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS).is_ok() {
                live.ir_on = false;
            }
        } else if live.te_on && !live.ir_on && unit.translation_off_before_ir().is_ok() {
            live.te_on = false;
        }
    }
    let (evidence, receipt) = attempt?;
    // Only now, with the unit shut down and the domain detached, can the
    // unit no longer reach the second-level frames.
    let released = second_level
        .release(&mut pmm::KernelFrames, &receipt)
        .map_err(|_| "table_frames_not_released")?;
    if released != SECOND_LEVEL_PAGES {
        return Err("table_frames_not_released");
    }
    Ok((evidence, probes))
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(unit_info) = recorded_unit() else {
        return fail("no_scoped_dmar_unit");
    };
    let Some(endpoint) = recorded_endpoint() else {
        return fail("no_resolved_endpoint");
    };
    let Some(function) = pci::qemu_single_class_on_bus0(CLASS) else {
        serial::write_fmt(format_args!("WOLFOS_{}_IOMMU_ERROR reason=no_single_{}_function\n", TAG, NAME));
        return false;
    };
    if unit_info.device.segment != 0
        || (function.bus, function.device, function.function)
            != (
                unit_info.device.bus,
                unit_info.device.device,
                unit_info.device.function,
            )
    {
        serial::write_fmt(format_args!("WOLFOS_{}_IOMMU_ERROR reason={}_function_not_the_recorded_one\n", TAG, NAME));
        return false;
    }
    let config = config_snapshot(function);
    let dword = |at: usize| {
        u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]])
    };
    let original_command = dword(4) as u16;
    // Firmware may have left the controller mastering the bus; stop it and
    // every other bus master before the remapping unit is touched.
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command & !COMMAND_BUS_MASTER,
    );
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
    // The device's register pages, then the unit's.
    let mut all = [(IOMMU_SLOT, unit_info.base); 5];
    all[..count].copy_from_slice(&registers[..count]);
    let pages = &all[..=count];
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

    // SAFETY: IOMMU_SLOT now maps exactly the unit's register page, UC and
    // supervisor-only, with no other alias; the window bounds every access.
    let window = unsafe {
        IommuMmioWindow::from_mapped(
            NonNull::new_unchecked(IOMMU_SLOT as *mut u8),
            unit_info.base,
            PAGE_BYTES,
        )
    };
    let Ok(mut window) = window else {
        unmap_all(&mut mapper);
        return fail("iommu_window");
    };
    let Described { version, cap, ecap, caps, fault_records, record_count } =
        match describe(&mut window, unit_info.base, unit_info.width) {
            Ok(unit) => unit,
            Err(reason) => {
                unmap_all(&mut mapper);
                return fail(reason);
            }
        };

    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        unmap_all(&mut mapper);
        return fail("frame_allocation_failed");
    };
    // Canary, root table, context table, then the IR table, queue and
    // status frames. The second-level pages are pinned for the domain.
    let mut extra = [0u64; 6];
    let mut allocated = 0;
    while allocated < extra.len() {
        let Some(frame) = pmm::allocate_frame() else {
            break;
        };
        page_bytes(hhdm, frame).fill(0);
        extra[allocated] = frame;
        allocated += 1;
    }
    let release_extra = |count: usize| {
        extra[..count]
            .iter()
            .fold(true, |ok, frame| pmm::free_frame(*frame).is_ok() & ok)
    };
    if allocated < extra.len() {
        let released = frames.release() & release_extra(allocated);
        unmap_all(&mut mapper);
        return fail(if released {
            "table_allocation_failed"
        } else {
            "table_allocation_and_release_failed"
        });
    }
    let [canary, root_phys, context_phys, ir_table, ir_queue, ir_status] = extra;
    let mut unit = Unitregs {
        window,
        hhdm,
        ir: VtdIrFrames {
            table: ir_table,
            queue: ir_queue,
            status: ir_status,
        },
        fault_records,
        record_count,
        iotlb_register: 0,
        iotlb_queued: 0,
        iec_queued: 0,
        iqa_latched: false,
    };

    serial::write_fmt(format_args!(
        "WOLFOS_{}_IOMMU_BEGIN bdf={:02x}:{:02x}.{} unit={:#x} version={:#x} cap={:#x} ecap={:#x} mgaw={} scope={} domain={} iova_base={:#x} other_bus_masters_stopped={} fault_records={}\n",
        TAG,
        function.bus,
        function.device,
        function.function,
        unit_info.base,
        version,
        cap,
        ecap,
        caps.maximum_guest_address_width,
        if unit_info.explicit_scope {
            "device"
        } else {
            "include_all"
        },
        DOMAIN,
        IOVA_BASE,
        others,
        record_count,
    ));

    let mut live = Live::default();
    let outcome = translated(
        hhdm,
        unit_info,
        endpoint,
        &mut unit,
        function,
        original_command,
        &mut frames,
        root_phys,
        context_phys,
        canary,
        &mut live,
    );
    let controller_was_enabled = live.controller_was_enabled;

    // translated() already stopped the device and switched translation and
    // remapping off through the owner where it could. Memory the device or
    // the unit might still reach is kept, never freed.
    let restored = !live.bme_on
        && !live.te_on
        && !live.ir_on
        && unit
            .r32(VTD_REG_GSTS)
            .is_ok_and(|status| status & (GSTS_TES | GSTS_QIES | GSTS_IRES) == 0);
    let returned = restored
        && frames.release()
        && release_extra(extra.len())
        && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_all(&mut mapper);

    let (evidence, probes) = match outcome {
        Ok(result) => result,
        Err(reason) => return fail(reason),
    };
    if !restored {
        return fail("device_or_unit_not_quiet");
    }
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
    driver::report(&evidence, controller_was_enabled, (read_only, write_only, read_write));
    serial::write_fmt(format_args!(
        "WOLFOS_{}_IOMMU_OK bdf={:02x}:{:02x}.{} sid={:#06x} canary={:#x} bypass_fault=1 bypass_reason={} bypass_status={:#x} bypass_overflow={} canary_intact=1 read_after_fault=1 revoked_iova={:#x} revoke_fault=1 revoke_status={:#x} revoke_overflow={} revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked={} te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1\n",
        TAG,
        function.bus,
        function.device,
        function.function,
        source_id(unit_info.device),
        canary,
        REASON_WRITE,
        probes.bypass_status,
        u8::from(probes.bypass_overflow),
        iova(REVOKED),
        probes.revoke_status,
        u8::from(probes.revoke_overflow),
        FRAMES,
    ));
    let [before, live, gate, after] = probes
        .isolation
        .map(|evidence| evidence.unwrap_or(DmaIsolationEvidence::denies_all()));
    serial::write_fmt(format_args!(
        "WOLFOS_{}_IOMMU_ISOLATION bdf={:02x}:{:02x}.{} before={} live={} live_permits={} live_missing={} gate={} gate_permits={} gate_missing={} remapping_through_io=1 iotlb_queued={} iotlb_register={} iec_queued={} remapping_off=1 iqa_latched={} after={} after_permits={}\n",
        TAG,
        function.bus,
        function.device,
        function.function,
        probe::text(&probe::digits(before)),
        probe::text(&probe::digits(live)),
        u8::from(live.permits_dma()),
        live.first_missing().unwrap_or("none"),
        probe::text(&probe::digits(gate)),
        u8::from(gate.permits_dma()),
        gate.first_missing().unwrap_or("none"),
        unit.iotlb_queued,
        unit.iotlb_register,
        unit.iec_queued,
        u8::from(unit.iqa_latched),
        probe::text(&probe::digits(after)),
        u8::from(after.permits_dma()),
    ));
    true
}
