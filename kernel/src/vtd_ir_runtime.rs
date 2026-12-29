//! VT-d interrupt-remapping runtime producer (ADR-0123).
//!
//! Publishes one interrupt-remapping table through queued
//! invalidation, proves every step by readback, and takes it down
//! again. Encodings come from [`crate::vtd_ir`] (ADR-0122); the
//! register semantics followed here are QEMU's (`vtd_handle_gcmd_*`,
//! `vtd_handle_iqt_write`, `vtd_fetch_inv_desc`,
//! `vtd_process_wait_desc`, `vtd_queued_inv_disable_check`).
//!
//! What this does not do yet: program an IRTE for a real source and
//! prove a remapped interrupt arrives, convert I/O APIC or MSI
//! sources to the remappable format, or feed sealed IR evidence to
//! the DMA validators. Until those land there is no production
//! caller: QEMU passes compatibility-format interrupts through while
//! IR is on, but hardware with CFI clear blocks them.

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
use super::{DeclaredUnit, IommuError, VTD_REG_ECAP, VTD_REG_GSTS, VTD_REG_RTADDR};
#[cfg(test)]
use super::{DeclaredUnits, FirmwareIommuBackend, MAX_DETECTED_IOMMU_UNITS};
#[cfg(any(test, vtd_driver_proof, feature = "qemu-iommu-smoke"))]
use super::{IommuUnitRegisters, check_unit_identity, DmaTablesApplied, VtdDmaDrain, VtdDomainIotlbFlushed, VtdIotlbGranularity, VtdDomainDetached, VtdContextCacheGranularity};
#[cfg(test)]
use super::{OsEnabledUnits, UNBOUND_UNIT, UnitBinding, materialize_declared};
#[cfg(test)]
use super::VTD_OWNERSHIP;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
use super::{VtdUnitOwner, vtd_owner_binds, vtd_owner_is_live, VTD_CAP_DRAIN_READ, VTD_CAP_DRAIN_WRITE, VtdContextTable, VtdRootTable, VtdRootTableVerified, VtdUnitState, poll_vtd_enabled, vtd_cap_bounds_domain, vtd_flush_preflight, vtd_token_binds, vtd_detach_preflight, vtd_source_id};
#[cfg(any(test, vtd_driver_proof, feature = "qemu-iommu-smoke"))]
use super::{VTD_REG_FSTS, VTD_REG_GCMD};
#[cfg(any(test, vtd_driver_proof, feature = "qemu-iommu-smoke"))]
use crate::dma_protection::DetachTarget;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
use core::sync::atomic::{Ordering, fence};
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
use crate::vtd_ir::{VTD_ECAP_IR, VTD_ECAP_QI, VTD_GCMD_IRE, VTD_GCMD_TE, VTD_GCMD_QIE, VTD_GCMD_SIRTP, VTD_GSTS_QIES, VTD_IRTE_NOT_PRESENT, VTD_REG_IQA, VTD_REG_IQH, VTD_REG_IQT, VTD_REG_IRTA, vtd_cc_device, vtd_gcmd_level, vtd_gcmd_one_shot, vtd_iec_global, vtd_iqa, vtd_iotlb_domain, vtd_irta, vtd_queue_offset, vtd_wait_status};
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
use crate::vtd_ir::{VTD_GSTS_IRES, VTD_GSTS_IRTPS, VTD_GSTS_RTPS, VTD_GSTS_TES};
use crate::vtd_ir::{vtd_iqa_entries, vtd_irta_entries};
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
use crate::vtd_ir::{VtdIrDelivery, VtdIrSourceCheck, vtd_iec_indexed, vtd_irte};
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
use crate::vtd_ir::vtd_cc_global;

/// IRTA size field: 2^(7 + 1) = 256 entries, one 4 KiB frame.
const IRTA_SIZE_FIELD: u8 = 7;
/// IQA queue size: 2^(0 + 8) = 256 128-bit descriptors, one frame.
const IQA_QUEUE_SIZE: u8 = 0;
/// Entries in the table this producer publishes.
pub const VTD_IR_TABLE_ENTRIES: usize = 256;
const QUEUE_SLOTS: u16 = 256;
/// FSTS Invalidation Queue Error (QEMU `VTD_FSTS_IQE`).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const FSTS_IQE: u32 = 1 << 4;
/// IQH queue-head field for 128-bit descriptors (`VTD_IQH_QH_MASK`).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const IQH_MASK: u64 = 0x7fff0;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const PAGE: u64 = 4096;

const _: () = assert!(vtd_irta_entries(IRTA_SIZE_FIELD) == VTD_IR_TABLE_ENTRIES as u64);
const _: () = assert!(vtd_iqa_entries(IQA_QUEUE_SIZE) == QUEUE_SLOTS as u64);

/// Physical addresses of the three frames the producer publishes:
/// the remapping table, the invalidation queue, and a word the
/// unit writes to report a completed wait descriptor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdIrFrames {
    pub table: u64,
    pub queue: u64,
    pub status: u64,
}

/// Register access plus the memory the producer owns for one unit.
///
/// Every write method must make the write visible to the unit
/// before it returns (on x86: a volatile store, then CLFLUSH of the
/// line and a fence). No coherency capability bit is relied on, so
/// the flush is unconditional.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub trait VtdIrPlatform: IommuUnitRegisters {
    fn ir_frames(&self) -> VtdIrFrames;
    fn write_irte(&mut self, index: usize, entry: [u64; 2]);
    fn read_irte(&mut self, index: usize) -> [u64; 2];
    fn write_descriptor(&mut self, slot: u16, descriptor: [u64; 2]);
    fn read_descriptor(&mut self, slot: u16) -> [u64; 2];
    fn write_status(&mut self, value: u32);
    fn read_status(&mut self) -> u32;
}

/// Sealed proof that this OS enabled interrupt remapping on one
/// VT-d unit with one table, under one owner epoch and one IR
/// generation: QIES, IRTPS and IRES each observed rising from clear
/// and holding on two reads, IQA and IRTA read back equal to what
/// was written, and a global interrupt-entry-cache invalidation
/// completed through the queue (wait status observed, IQH caught
/// up, no queue error). Fields are private; the only constructor is
/// [`enable_vtd_interrupt_remapping`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdIrEnabled {
    register_base: u64,
    segment: u16,
    owner_epoch: u64,
    generation: u64,
    irta: u64,
    iqa: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdIrEnabled {
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn irta(&self) -> u64 {
        self.irta
    }
    pub const fn iqa(&self) -> u64 {
        self.iqa
    }
    #[cfg(test)]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

/// Proof that IRE and QIE were observed clear on two reads after
/// this owner's interrupt remapping, and that every IR token of the
/// owner was revoked. IRTPS stays set: QEMU never clears it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdIrShutdownVerified {
    register_base: u64,
    segment: u16,
    owner_epoch: u64,
    gsts: u32,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdIrShutdownVerified {
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn gsts(&self) -> u32 {
        self.gsts
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn frames_valid(frames: VtdIrFrames, width: u8) -> Result<(u64, u64), IommuError> {
    let irta = vtd_irta(frames.table, IRTA_SIZE_FIELD, width).map_err(|_| IommuError::InvalidPage)?;
    let iqa = vtd_iqa(frames.queue, IQA_QUEUE_SIZE, width).map_err(|_| IommuError::InvalidPage)?;
    vtd_wait_status(frames.status, 1, width).map_err(|_| IommuError::InvalidPage)?;
    let table = frames.table / PAGE;
    let queue = frames.queue / PAGE;
    let status = frames.status / PAGE;
    if table == queue || status == table || status == queue {
        return Err(IommuError::InvalidPage);
    }
    Ok((irta, iqa))
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn read_gsts<P: IommuUnitRegisters>(regs: &mut P) -> Result<u32, IommuError> {
    let gsts = regs.read32(VTD_REG_GSTS)?;
    if gsts == u32::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    Ok(gsts)
}

/// Bounded poll until GSTS shows `want` set (or clear) on two
/// consecutive reads. Any bit in `forbidden` refuses at once.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn poll_gsts<P: IommuUnitRegisters>(
    regs: &mut P,
    want: u32,
    set: bool,
    forbidden: u32,
    max_polls: usize,
) -> Result<u32, IommuError> {
    let mut stable = 0usize;
    for _ in 0..max_polls {
        let gsts = read_gsts(regs)?;
        if gsts & forbidden != 0 {
            return Err(IommuError::DeviceMismatch);
        }
        let reached = if set { gsts & want == want } else { gsts & want == 0 };
        if reached {
            stable += 1;
            if stable >= 2 {
                return Ok(gsts);
            }
        } else {
            stable = 0;
        }
        core::hint::spin_loop();
    }
    Err(IommuError::EnableTimeout)
}

/// Queue `descriptors` followed by a status-write wait, advance IQT,
/// and wait for the status word, the head and a clean FSTS.IQE.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn submit_and_wait<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    width: u8,
    descriptors: &[[u64; 2]],
    cookie: u32,
    max_polls: usize,
) -> Result<(), IommuError> {
    if descriptors.len() + 1 >= usize::from(QUEUE_SLOTS) || cookie == 0 {
        return Err(IommuError::InvalidationQueueError);
    }
    if platform.read32(VTD_REG_FSTS)? & FSTS_IQE != 0 {
        return Err(IommuError::InvalidationQueueError);
    }
    let frames = platform.ir_frames();
    let wait = vtd_wait_status(frames.status, cookie, width).map_err(|_| IommuError::InvalidPage)?;
    platform.write_status(0);
    if platform.read_status() != 0 {
        return Err(IommuError::CorruptTable);
    }
    let mut slot = owner.queue_tail;
    for descriptor in descriptors.iter().copied().chain(core::iter::once(wait)) {
        platform.write_descriptor(slot, descriptor);
        if platform.read_descriptor(slot) != descriptor {
            return Err(IommuError::CorruptTable);
        }
        slot = (slot + 1) % QUEUE_SLOTS;
    }
    let tail = vtd_queue_offset(u64::from(slot), u64::from(QUEUE_SLOTS))
        .map_err(|_| IommuError::InvalidationQueueError)?;
    platform.write64(VTD_REG_IQT, tail)?;
    owner.queue_tail = slot;
    for _ in 0..max_polls {
        if platform.read32(VTD_REG_FSTS)? & FSTS_IQE != 0 {
            return Err(IommuError::InvalidationQueueError);
        }
        if platform.read_status() == cookie && platform.read64(VTD_REG_IQH)? & IQH_MASK == tail {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(IommuError::EnableTimeout)
}

/// Enable interrupt remapping on `unit` with an empty table.
///
/// Refuses before any register access on: zero poll budget, frames
/// that are unaligned, overlapping or outside the address width, an
/// owner or accessor not bound to `unit`, or IR already started by
/// this owner. Then requires ECAP QI and IR, and GSTS showing at
/// most RTPS (so QIES, IRTPS and IRES transitions are observed, not
/// stale; IRTPS latches in QEMU, so a second enable in one boot
/// refuses, unless the owner was told to expect it). Every IRTE is written not-present and read back, the
/// queue cleared, IQH confirmed at 0, and only then is the owner
/// marked IR-live and a generation minted, before the first write.
///
/// Order: IQT=0, IQA, GCMD QIE (levels kept from GSTS), QIES x2, IQA
/// readback; IRTA write and readback, GCMD SIRTP, IRTPS x2; global
/// IEC + wait through the queue; GCMD IRE, IRES x2; final GSTS must
/// be exactly the starting RTPS plus QIES, IRTPS and IRES. A failure
/// after the first write runs the rollback in
/// [`disable_vtd_interrupt_remapping`] and still returns the
/// original error; the owner stays IR-live unless rollback verified.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn enable_vtd_interrupt_remapping<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    max_polls: usize,
) -> Result<VtdIrEnabled, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    let width = unit.physical_address_width;
    let (irta, iqa) = frames_valid(platform.ir_frames(), width)?;
    vtd_owner_binds(owner, platform, unit)?;
    check_unit_identity(platform, unit)?;
    if owner.ir_may_be_live {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    if owner.ir_generation() >= super::OWNERSHIP_COUNTER_LIMIT {
        return Err(IommuError::PublicationGenerationExhausted);
    }
    let ecap = platform.read64(VTD_REG_ECAP)?;
    if ecap == u64::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    if ecap & (VTD_ECAP_QI | VTD_ECAP_IR) != VTD_ECAP_QI | VTD_ECAP_IR {
        return Err(IommuError::InterruptRemappingUnsupported);
    }
    let start = read_gsts(platform)?;
    if start & (VTD_GSTS_QIES | VTD_GSTS_IRES) != 0 {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    // Translation must be off and nothing but a latched RTPS set, and IRTPS
    // where the owner knows of an earlier shutdown.
    if start & !(VTD_GSTS_RTPS | owner.latched) != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    for index in 0..VTD_IR_TABLE_ENTRIES {
        platform.write_irte(index, VTD_IRTE_NOT_PRESENT);
    }
    for index in 0..VTD_IR_TABLE_ENTRIES {
        if platform.read_irte(index) != VTD_IRTE_NOT_PRESENT {
            return Err(IommuError::CorruptTable);
        }
    }
    for slot in 0..QUEUE_SLOTS {
        platform.write_descriptor(slot, [0, 0]);
    }
    if platform.read64(VTD_REG_IQH)? & IQH_MASK != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    // The owner is exclusive and the limit was checked above, so
    // this mint cannot be refused; it still goes through the
    // non-wrapping counter.
    let generation = super::VTD_OWNERSHIP.mint_ir_generation(owner.slot)?;
    owner.ir_may_be_live = true;
    owner.queue_tail = 0;
    match enable_steps(owner, platform, unit, start, irta, iqa, max_polls) {
        Ok(()) => Ok(VtdIrEnabled {
            register_base: unit.register_base,
            segment: unit.segment,
            owner_epoch: owner.epoch,
            generation,
            irta,
            iqa,
        }),
        Err(error) => {
            let _ = disable_vtd_interrupt_remapping(owner, platform, unit, max_polls);
            Err(error)
        }
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn enable_steps<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    start: u32,
    irta: u64,
    iqa: u64,
    max_polls: usize,
) -> Result<(), IommuError> {
    let width = unit.physical_address_width;
    platform.write64(VTD_REG_IQT, 0)?;
    platform.write64(VTD_REG_IQA, iqa)?;
    let gcmd = vtd_gcmd_level(start, VTD_GCMD_QIE, true).map_err(|_| IommuError::DeviceMismatch)?;
    platform.write32(VTD_REG_GCMD, gcmd)?;
    poll_gsts(
        platform,
        VTD_GSTS_QIES,
        true,
        (VTD_GSTS_TES | VTD_GSTS_IRES | VTD_GSTS_IRTPS) & !owner.latched,
        max_polls,
    )?;
    // QEMU reports IQA only once QIE has latched it.
    if platform.read64(VTD_REG_IQA)? != iqa {
        return Err(IommuError::BasesVerificationFailed);
    }
    platform.write64(VTD_REG_IRTA, irta)?;
    if platform.read64(VTD_REG_IRTA)? != irta {
        return Err(IommuError::BasesVerificationFailed);
    }
    let gsts = read_gsts(platform)?;
    if gsts != start | VTD_GSTS_QIES {
        return Err(IommuError::DeviceMismatch);
    }
    let gcmd = vtd_gcmd_one_shot(gsts, VTD_GCMD_SIRTP).map_err(|_| IommuError::DeviceMismatch)?;
    platform.write32(VTD_REG_GCMD, gcmd)?;
    let gsts = poll_gsts(
        platform,
        VTD_GSTS_IRTPS,
        true,
        VTD_GSTS_TES | VTD_GSTS_IRES,
        max_polls,
    )?;
    if gsts & VTD_GSTS_QIES == 0 {
        return Err(IommuError::DeviceMismatch);
    }
    let cookie = (owner.ir_generation() as u32) | 1;
    submit_and_wait(owner, platform, width, &[vtd_iec_global()], cookie, max_polls)?;
    let gsts = read_gsts(platform)?;
    if gsts != start | VTD_GSTS_QIES | VTD_GSTS_IRTPS {
        return Err(IommuError::DeviceMismatch);
    }
    let gcmd = vtd_gcmd_level(gsts, VTD_GCMD_IRE, true).map_err(|_| IommuError::DeviceMismatch)?;
    platform.write32(VTD_REG_GCMD, gcmd)?;
    poll_gsts(platform, VTD_GSTS_IRES, true, VTD_GSTS_TES, max_polls)?;
    if read_gsts(platform)? != start | VTD_GSTS_QIES | VTD_GSTS_IRTPS | VTD_GSTS_IRES {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(())
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn token_binds(owner: &VtdUnitOwner, token: &VtdIrEnabled) -> Result<(), IommuError> {
    vtd_owner_is_live(owner)?;
    if token.register_base != owner.register_base || token.segment != owner.segment {
        return Err(IommuError::DeviceMismatch);
    }
    // Every path that clears `ir_may_be_live` advances the
    // generation first, so the generation alone revokes.
    if token.owner_epoch != owner.epoch || token.generation != owner.ir_generation() {
        return Err(IommuError::BasesVerificationFailed);
    }
    Ok(())
}

/// Live re-check of an IR token: owner live and still IR-live at
/// the token's generation, GSTS still shows QIES, IRTPS and IRES
/// with TE unchanged by this check, and IRTA and IQA still read
/// back the token's values. Refuses a stale or foreign token before
/// any register access.
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
pub fn recheck_vtd_ir_enabled<P: VtdIrPlatform>(
    owner: &VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
) -> Result<u32, IommuError> {
    vtd_owner_binds(owner, platform, unit)?;
    token_binds(owner, token)?;
    let gsts = read_gsts(platform)?;
    let required = VTD_GSTS_QIES | VTD_GSTS_IRTPS | VTD_GSTS_IRES;
    if gsts & required != required {
        return Err(IommuError::DeviceMismatch);
    }
    if platform.read64(VTD_REG_IRTA)? != token.irta || platform.read64(VTD_REG_IQA)? != token.iqa {
        return Err(IommuError::BasesVerificationFailed);
    }
    Ok(gsts)
}

/// GSTS this OS's producers leave on a unit that translates with a
/// verified root table and has interrupt remapping live (ADR-0164).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const TRANSLATING_UNDER_IR: u32 =
    VTD_GSTS_TES | VTD_GSTS_RTPS | VTD_GSTS_QIES | VTD_GSTS_IRTPS | VTD_GSTS_IRES;

/// Enable DMA translation on a unit whose interrupt remapping this
/// owner enabled (ADR-0164). The root-table path
/// (`enable_vtd_unit_os_after_root_verified`) requires GSTS to show
/// only RTPS, so it refuses such a unit; this one keeps QIE and IRE
/// as levels in the single GCMD write.
///
/// Zero budget, an unbound owner or accessor, and a stale or foreign
/// root or IR token refuse before any register access. Then GSTS
/// must read exactly RTPS, QIES, IRTPS and IRES (TE already set
/// refuses as already enabled), and RTADDR, IRTA and IQA must read
/// back the tokens' values. GCMD is written once with TE, QIE and
/// IRE; TE must then read set on two consecutive polls with RTPS
/// held, and the final GSTS must be the starting value plus TES.
/// On a refusal after the write the caller must treat the unit as
/// possibly translating and keep DMA denied.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn enable_vtd_translation_under_ir<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    root: &VtdRootTableVerified,
    ir: &VtdIrEnabled,
    max_polls: usize,
) -> Result<VtdUnitState, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_binds(owner, platform, unit)?;
    check_unit_identity(platform, unit)?;
    vtd_token_binds(owner, root)?;
    token_binds(owner, ir)?;
    let gsts = read_gsts(platform)?;
    if gsts & VTD_GSTS_TES != 0 {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    let ir_live = TRANSLATING_UNDER_IR & !VTD_GSTS_TES;
    if gsts != ir_live {
        return Err(IommuError::DeviceMismatch);
    }
    if platform.read64(VTD_REG_RTADDR)? != root.root_table_address
        || platform.read64(VTD_REG_IRTA)? != ir.irta
        || platform.read64(VTD_REG_IQA)? != ir.iqa
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    let before = VtdUnitState::from_snapshot(
        unit.register_base,
        unit.physical_address_width,
        unit.segment,
        gsts,
    )?;
    let gcmd = vtd_gcmd_level(gsts, VTD_GCMD_TE, true).map_err(|_| IommuError::DeviceMismatch)?;
    platform.write32(VTD_REG_GCMD, gcmd)?;
    let after = poll_vtd_enabled(platform, unit, before, max_polls)?;
    if read_gsts(platform)? != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(after)
}

/// Domain-selective IOTLB invalidation through the invalidation
/// queue, for a unit with queued invalidation enabled (ADR-0164).
/// Register-based invalidation is unavailable there: QEMU ignores
/// IOTLB and CCMD register writes while QI is enabled, and
/// [`super::flush_vtd_domain_iotlb`] refuses such a unit.
///
/// Refuses before any register access everything the register path
/// refuses before access (budget, table format, live owner, unit
/// match, root token, root and context path), an owner or accessor
/// not bound to `unit`, and a stale or foreign IR token. Then GSTS
/// must read exactly TES, RTPS, QIES, IRTPS and IRES, RTADDR, IRTA
/// and IQA must read back the tokens' values, and CAP.ND must bound
/// the domain id. One IOTLB descriptor (domain granularity, DR/DW as
/// CAP allows) and a status-write wait are queued; completion needs
/// the wait status, IQH caught up and FSTS.IQE clear, and GSTS must
/// still read the same afterwards. The queue reports no actual
/// granularity, so the evidence records the requested one (domain).
/// On a refusal after IQT was written the caller must record the
/// invalidation as failed.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn flush_vtd_domain_iotlb_queued<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    root: &VtdRootTableVerified,
    ir: &VtdIrEnabled,
    root_table: &VtdRootTable<'_>,
    context: &VtdContextTable<'_>,
    tables: DmaTablesApplied,
    max_polls: usize,
) -> Result<VtdDomainIotlbFlushed, IommuError> {
    let request = vtd_flush_preflight(
        owner,
        root,
        platform.register_base(),
        root_table,
        context,
        tables,
        max_polls,
    )?;
    vtd_owner_binds(owner, platform, unit)?;
    token_binds(owner, ir)?;
    if read_gsts(platform)? != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    if platform.read64(VTD_REG_RTADDR)? != root.root_table_address
        || platform.read64(VTD_REG_IRTA)? != ir.irta
        || platform.read64(VTD_REG_IQA)? != ir.iqa
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    let domain_id = request.domain_id();
    let cap = vtd_cap_bounds_domain(platform, domain_id)?;
    let drain = VtdDmaDrain {
        reads: cap & VTD_CAP_DRAIN_READ != 0,
        writes: cap & VTD_CAP_DRAIN_WRITE != 0,
    };
    let descriptor =
        vtd_iotlb_domain(domain_id, drain.reads, drain.writes).map_err(|_| IommuError::InvalidDomain)?;
    let cookie = (owner.ir_generation() as u32) | 1;
    submit_and_wait(owner, platform, unit.physical_address_width, &[descriptor], cookie, max_polls)?;
    if read_gsts(platform)? != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(VtdDomainIotlbFlushed {
        request,
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        root_generation: root.generation,
        granularity: VtdIotlbGranularity::Domain,
        drain,
        queued: true,
    })
}

/// Detach a retired domain's device from its id on a unit with queued
/// invalidation enabled, and return sealed evidence (ADR-0165). The
/// register detach ([`super::detach_vtd_domain`]) needs CCMD and the
/// IOTLB register, which QEMU ignores while QI is on, so it refuses
/// such a unit.
///
/// Refuses before any register access everything the register detach
/// refuses before access (`vtd_detach_preflight`), an owner or accessor
/// not bound to `unit`, and a stale or foreign IR token. Then, still
/// before the entry is touched: GSTS must read exactly TES, RTPS, QIES,
/// IRTPS and IRES; RTADDR, IRTA and IQA must read back the tokens'
/// values; CAP.ND must bound the id; FSTS.IQE must be clear. Then it
/// clears the context entry and reads it back absent, queues a global
/// context-cache invalidation and waits for it, then queues the domain
/// IOTLB invalidation (DR/DW as CAP allows) and waits for it, each wait
/// needing the status write, IQH caught up and FSTS.IQE clear. GSTS
/// must read the same afterwards. Any refusal after the entry was
/// cleared leaves the device blocked and returns no evidence, so the
/// id stays leased.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn detach_vtd_domain_queued<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    root: &VtdRootTableVerified,
    ir: &VtdIrEnabled,
    root_table: &VtdRootTable<'_>,
    context: &mut VtdContextTable<'_>,
    target: DetachTarget,
    second_level_root: u64,
    max_polls: usize,
) -> Result<VtdDomainDetached, IommuError> {
    let (device, domain_id) = vtd_detach_preflight(
        owner,
        root,
        platform.register_base(),
        root_table,
        context,
        target,
        second_level_root,
        max_polls,
    )?;
    vtd_owner_binds(owner, platform, unit)?;
    token_binds(owner, ir)?;
    if read_gsts(platform)? != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    if platform.read64(VTD_REG_RTADDR)? != root.root_table_address
        || platform.read64(VTD_REG_IRTA)? != ir.irta
        || platform.read64(VTD_REG_IQA)? != ir.iqa
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    let cap = vtd_cap_bounds_domain(platform, domain_id)?;
    let drain = VtdDmaDrain {
        reads: cap & VTD_CAP_DRAIN_READ != 0,
        writes: cap & VTD_CAP_DRAIN_WRITE != 0,
    };
    let iotlb =
        vtd_iotlb_domain(domain_id, drain.reads, drain.writes).map_err(|_| IommuError::InvalidDomain)?;
    if platform.read32(VTD_REG_FSTS)? & FSTS_IQE != 0 {
        return Err(IommuError::InvalidationQueueError);
    }
    context.remove_second_level(device, domain_id, second_level_root)?;
    if !context.is_absent(device) {
        return Err(IommuError::CorruptTable);
    }
    fence(Ordering::SeqCst);
    let width = unit.physical_address_width;
    let cookie = (owner.ir_generation() as u32) | 1;
    // The context cache first and on its own, as the register detach
    // does: no IOTLB entry may be refilled through the old context entry
    // after the IOTLB flush.
    // ADR-0173: device-selective, for this device's entry only.
    let context_cache =
        vtd_cc_device(domain_id, vtd_source_id(device)).map_err(|_| IommuError::InvalidDomain)?;
    submit_and_wait(owner, platform, width, &[context_cache], cookie, max_polls)?;
    submit_and_wait(owner, platform, width, &[iotlb], cookie, max_polls)?;
    if read_gsts(platform)? != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(VtdDomainDetached {
        target,
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        root_generation: root.generation,
        granularity: VtdIotlbGranularity::Domain,
        context_cache: VtdContextCacheGranularity::Device,
        drain,
        queued: true,
    })
}

/// GSTS of a unit whose interrupt remapping this OS enabled, with a
/// verified root table and translation off (ADR-0166).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const IR_LIVE_UNTRANSLATED: u32 = TRANSLATING_UNDER_IR & !VTD_GSTS_TES;

/// Sealed proof that one device's absent context entry was installed
/// for one domain on a unit with queued invalidation enabled, read
/// back exactly, and the context cache invalidated through the queue
/// (ADR-0166). Fields are private; the only constructor is
/// [`attach_vtd_domain_queued`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
pub struct VtdDomainAttached {
    register_base: u64,
    owner_epoch: u64,
    root_generation: u64,
    device: super::PciFunction,
    domain_id: u16,
    second_level_root: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
impl VtdDomainAttached {
    #[cfg(test)]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }
    pub const fn domain_id(&self) -> u16 {
        self.domain_id
    }
    pub const fn second_level_root(&self) -> u64 {
        self.second_level_root
    }
}

/// Attach a device to a domain on a unit with queued invalidation
/// enabled (ADR-0166): the inverse of [`detach_vtd_domain_queued`].
/// The root-table publication's context-cache flush uses CCMD, which
/// QEMU ignores while QI is on, so an entry installed after IR came up
/// needs its context-cache invalidation through the queue. With
/// caching mode set a unit may cache not-present entries, so the
/// not-present to present change is invalidated, not assumed visible.
///
/// Refuses before any register access: zero budget, a dead owner, an
/// owner or accessor not bound to `unit`, a stale or foreign root or IR token, a
/// root table or context table that is not the token's path for the
/// device's bus, domain 0, a second-level root that is not a valid
/// table page, and a device whose entry is not absent (a live entry is
/// detached first, never overwritten). Then, before the entry is
/// written: GSTS must read exactly RTPS, QIES, IRTPS and IRES, with or
/// without TES; RTADDR, IRTA and IQA must read back the tokens' values;
/// CAP.ND must bound the id; FSTS.IQE must be clear. Then the entry is
/// installed and read back, and a global context-cache invalidation is
/// queued and waited for (status write, IQH caught up, FSTS.IQE clear).
/// GSTS must read the same afterwards. On a refusal after the entry was
/// written the caller must treat the device as attached: keep its bus
/// mastering off and detach it before the domain id is reused.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
pub fn attach_vtd_domain_queued<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    root: &VtdRootTableVerified,
    ir: &VtdIrEnabled,
    root_table: &VtdRootTable<'_>,
    context: &mut VtdContextTable<'_>,
    device: super::PciFunction,
    domain_id: u16,
    second_level_root: u64,
    max_polls: usize,
) -> Result<VtdDomainAttached, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_is_live(owner)?;
    vtd_owner_binds(owner, platform, unit)?;
    vtd_token_binds(owner, root)?;
    token_binds(owner, ir)?;
    if root_table.physical_address() != root.root_table_address
        || root_table.segment() != owner.segment
        || context.segment != owner.segment
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    if domain_id == 0 {
        return Err(IommuError::InvalidDomain);
    }
    super::validate_table_page(second_level_root, context.physical_width)?;
    if !root_table.contains_context_table(device.bus, context.physical_address())
        || !context.is_absent(device)
    {
        return Err(IommuError::MappingMismatch);
    }
    let gsts = read_gsts(platform)?;
    if gsts != IR_LIVE_UNTRANSLATED && gsts != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    if platform.read64(VTD_REG_RTADDR)? != root.root_table_address
        || platform.read64(VTD_REG_IRTA)? != ir.irta
        || platform.read64(VTD_REG_IQA)? != ir.iqa
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    vtd_cap_bounds_domain(platform, domain_id)?;
    if platform.read32(VTD_REG_FSTS)? & FSTS_IQE != 0 {
        return Err(IommuError::InvalidationQueueError);
    }
    context.install_second_level(device, domain_id, second_level_root)?;
    if !context.contains_second_level(device, domain_id, second_level_root) {
        return Err(IommuError::CorruptTable);
    }
    fence(Ordering::SeqCst);
    let cookie = (owner.ir_generation() as u32) | 1;
    submit_and_wait(owner, platform, unit.physical_address_width, &[vtd_cc_global()], cookie, max_polls)?;
    if read_gsts(platform)? != gsts {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(VtdDomainAttached {
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        root_generation: root.generation,
        device,
        domain_id,
        second_level_root,
    })
}

/// Switch DMA translation off on a unit that translates under
/// interrupt remapping (ADR-0166): the inverse of
/// [`enable_vtd_translation_under_ir`]. Writing GCMD as 0, as the
/// root-only recovery does, would also clear QIE and IRE; this keeps
/// both as levels, so interrupt remapping stays up and can be taken
/// down through [`disable_vtd_interrupt_remapping`] afterwards.
///
/// The caller must have stopped bus mastering first: with TE clear the
/// unit passes DMA through untranslated.
///
/// Zero budget, an unbound owner or accessor, and a stale or foreign
/// root or IR token refuse before any register access. GSTS must read
/// exactly TES, RTPS, QIES, IRTPS and IRES. GCMD is written once with
/// TE clear and QIE and IRE set; TES must then read clear on two
/// consecutive polls, and the final GSTS must be exactly RTPS, QIES,
/// IRTPS and IRES. Returns that GSTS.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn disable_vtd_translation_under_ir<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    root: &VtdRootTableVerified,
    ir: &VtdIrEnabled,
    max_polls: usize,
) -> Result<u32, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_binds(owner, platform, unit)?;
    check_unit_identity(platform, unit)?;
    vtd_token_binds(owner, root)?;
    token_binds(owner, ir)?;
    let gsts = read_gsts(platform)?;
    if gsts != TRANSLATING_UNDER_IR {
        return Err(IommuError::DeviceMismatch);
    }
    let gcmd = vtd_gcmd_level(gsts, VTD_GCMD_TE, false).map_err(|_| IommuError::DeviceMismatch)?;
    platform.write32(VTD_REG_GCMD, gcmd)?;
    poll_gsts(platform, VTD_GSTS_TES, false, 0, max_polls)?;
    let gsts = read_gsts(platform)?;
    if gsts != IR_LIVE_UNTRANSLATED {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(gsts)
}

/// Take interrupt remapping down on `unit` and revoke this owner's
/// IR tokens. Also the rollback for a partial enable.
///
/// Clears IRE (levels kept from GSTS) and waits for IRES clear on
/// two reads; if QIES is set, queues a status-write wait so the
/// queue is drained with a wait as its last descriptor (QEMU's
/// condition for QIE disable), clears QIE and waits for QIES clear
/// on two reads. Succeeds only when IRES and QIES then read clear on
/// two further reads; only then is the owner marked not IR-live, so
/// the frames may be released. Zero budget or an unbound owner
/// refuse before any register access.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn disable_vtd_interrupt_remapping<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    max_polls: usize,
) -> Result<VtdIrShutdownVerified, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_binds(owner, platform, unit)?;
    check_unit_identity(platform, unit)?;
    // Revoke first: no token may outlive the start of a shutdown.
    // Saturates at the terminal value, so a token minted at the
    // counter limit dies here too.
    super::VTD_OWNERSHIP.advance_ir_generation(owner.slot);
    let gsts = read_gsts(platform)?;
    if gsts & VTD_GSTS_IRES != 0 {
        let gcmd = vtd_gcmd_level(gsts, VTD_GCMD_IRE, false).map_err(|_| IommuError::DeviceMismatch)?;
        platform.write32(VTD_REG_GCMD, gcmd)?;
        poll_gsts(platform, VTD_GSTS_IRES, false, 0, max_polls)
            .map_err(|_| IommuError::ShutdownNotVerified)?;
    }
    let gsts = read_gsts(platform)?;
    if gsts & VTD_GSTS_QIES != 0 {
        let cookie = (owner.ir_generation() as u32) | 1;
        submit_and_wait(owner, platform, unit.physical_address_width, &[], cookie, max_polls)?;
        let gsts = read_gsts(platform)?;
        let gcmd = vtd_gcmd_level(gsts, VTD_GCMD_QIE, false).map_err(|_| IommuError::DeviceMismatch)?;
        platform.write32(VTD_REG_GCMD, gcmd)?;
        poll_gsts(platform, VTD_GSTS_QIES, false, 0, max_polls)
            .map_err(|_| IommuError::ShutdownNotVerified)?;
    }
    let gsts = poll_gsts(platform, VTD_GSTS_IRES | VTD_GSTS_QIES, false, 0, max_polls)
    .map_err(|_| IommuError::ShutdownNotVerified)?;
    owner.ir_may_be_live = false;
    owner.queue_tail = 0;
    Ok(VtdIrShutdownVerified {
        register_base: unit.register_base,
        segment: unit.segment,
        owner_epoch: owner.epoch,
        gsts,
    })
}

/// Proof that one IRTE of a live IR token was written, read back
/// exactly, and its interrupt-entry cache entry invalidated through
/// the queue (wait status observed, IQH caught up, no queue error).
/// Fields are private; the only constructor is [`install_vtd_irte`],
/// and [`remove_vtd_irte`] consumes it.
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
pub struct VtdIrteInstalled {
    register_base: u64,
    owner_epoch: u64,
    generation: u64,
    index: u16,
    entry: [u64; 2],
}

#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
impl VtdIrteInstalled {
    #[cfg(any(test, protected_desktop))]
    pub const fn index(&self) -> u16 {
        self.index
    }
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn entry(&self) -> [u64; 2] {
        self.entry
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
fn irte_preflight<P: VtdIrPlatform>(
    owner: &VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    index: u16,
    max_polls: usize,
) -> Result<(), IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if usize::from(index) >= VTD_IR_TABLE_ENTRIES {
        return Err(IommuError::InvalidPage);
    }
    recheck_vtd_ir_enabled(owner, platform, unit, token).map(|_| ())
}

#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
fn write_irte_and_invalidate<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    index: u16,
    entry: [u64; 2],
    max_polls: usize,
) -> Result<(), IommuError> {
    let iec = vtd_iec_indexed(index, 0).map_err(|_| IommuError::InvalidPage)?;
    platform.write_irte(usize::from(index), entry);
    if platform.read_irte(usize::from(index)) != entry {
        return Err(IommuError::CorruptTable);
    }
    let cookie = (owner.ir_generation() as u32) | 1;
    submit_and_wait(owner, platform, unit.physical_address_width, &[iec], cookie, max_polls)
}

/// Make IRTE `index` present: fixed, physical, edge delivery of
/// `vector` to xAPIC `apic_id`, accepted only from `requester_id`
/// (all 16 bits). Needs a live token (re-checked against the unit
/// first) and a slot that reads not-present, so a live entry is
/// never overwritten. A failed write or invalidation leaves the
/// entry in an unknown state; the caller must not use the index and
/// must shut IR down, which stops the table being used at all.
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
pub fn install_vtd_irte<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    index: u16,
    vector: u8,
    apic_id: u8,
    requester_id: u16,
    max_polls: usize,
) -> Result<VtdIrteInstalled, IommuError> {
    let entry = vtd_irte(
        vector,
        VtdIrDelivery::FixedPhysicalEdge { apic_id },
        VtdIrSourceCheck::Exact { requester_id },
    )
    .map_err(|_| IommuError::InvalidPage)?;
    irte_preflight(owner, platform, unit, token, index, max_polls)?;
    if platform.read_irte(usize::from(index)) != VTD_IRTE_NOT_PRESENT {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    write_irte_and_invalidate(owner, platform, unit, index, entry, max_polls)?;
    Ok(VtdIrteInstalled {
        register_base: unit.register_base,
        owner_epoch: owner.epoch,
        generation: token.generation,
        index,
        entry,
    })
}

/// Make an installed IRTE not-present again and invalidate its
/// cache entry. The handle must come from this token and the slot
/// must still hold exactly the installed entry. Returns the index.
#[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
pub fn remove_vtd_irte<P: VtdIrPlatform>(
    owner: &mut VtdUnitOwner,
    platform: &mut P,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    installed: VtdIrteInstalled,
    max_polls: usize,
) -> Result<u16, IommuError> {
    if installed.register_base != token.register_base
        || installed.owner_epoch != token.owner_epoch
        || installed.generation != token.generation
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    irte_preflight(owner, platform, unit, token, installed.index, max_polls)?;
    if platform.read_irte(usize::from(installed.index)) != installed.entry {
        return Err(IommuError::CorruptTable);
    }
    write_irte_and_invalidate(
        owner,
        platform,
        unit,
        installed.index,
        VTD_IRTE_NOT_PRESENT,
        max_polls,
    )?;
    Ok(installed.index)
}

/// Sealed interrupt-remapping evidence for a complete declared VT-d
/// set (ADR-0125): every declared unit has a live owner and a
/// `VtdIrEnabled` token, and each unit's registers read back IRES,
/// QIES and IRTPS with the token's IRTA and IQA at the moment of
/// minting. Each unit's owner epoch and IR generation are recorded,
/// so the evidence goes stale as soon as any unit's IR is disabled
/// or rolled back, its owner is dropped or the unit is poisoned
/// ([`Self::is_current`]). Fields are private and the producer below
/// is the only kernel constructor, so validators consume this value
/// instead of caller-supplied counts.
///
/// What it does not prove: that every interrupt source of a device
/// is in remappable format, or that firmware left no compatibility
/// path open (CFIS). Those belong to the source-programming side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct OsRemappedInterrupts {
    family: FirmwareIommuBackend,
    remapped: u32,
    declared: u32,
    unit_count: usize,
    segments: [u16; MAX_DETECTED_IOMMU_UNITS],
    register_bases: [u64; MAX_DETECTED_IOMMU_UNITS],
    bindings: [UnitBinding; MAX_DETECTED_IOMMU_UNITS],
    /// Host-test fixtures only: fixed currency for consumers outside
    /// this module that cannot own real units.
    #[cfg(test)]
    fixture_current: Option<bool>,
}

#[cfg(test)]
impl OsRemappedInterrupts {
    /// Units whose interrupt remapping this OS enabled and re-checked.
    pub const fn remapped(self) -> u32 {
        self.remapped
    }

    /// Declared units covered by the producing call (complete set).
    pub const fn declared(self) -> u32 {
        self.declared
    }

    /// Backend family of the producer that minted this evidence.
    pub const fn family(self) -> FirmwareIommuBackend {
        self.family
    }

    /// Exactly the same units, by segment and register base, as the
    /// translation-enable result `units`: interrupt remapping is
    /// required on every unit that translates DMA, and evidence for
    /// a different set proves nothing about this one.
    pub fn covers_same_units(&self, units: &OsEnabledUnits) -> bool {
        let mine = &self.register_bases[..self.unit_count];
        let theirs = &units.register_bases[..units.unit_count];
        self.unit_count != 0
            && self.unit_count == units.unit_count
            && (0..self.unit_count).all(|i| {
                (0..units.unit_count).any(|j| {
                    mine[i] == theirs[j] && self.segments[i] == units.segments[j]
                })
            })
            // Both directions, so a repeated unit on either side
            // cannot stand in for a missing one.
            && (0..units.unit_count).all(|j| {
                (0..self.unit_count).any(|i| {
                    mine[i] == theirs[j] && self.segments[i] == units.segments[j]
                })
            })
    }

    /// Whether the IR enable this evidence attests is still in force
    /// as far as the OS's ownership state shows: every unit's owner
    /// live under the same epoch and its IR generation unchanged.
    /// Not a register readback.
    pub fn is_current(&self) -> bool {
        #[cfg(test)]
        if let Some(current) = self.fixture_current {
            return current;
        }
        self.family == FirmwareIommuBackend::IntelVtd
            && self.unit_count != 0
            && self.bindings[..self.unit_count]
                .iter()
                .all(|binding| VTD_OWNERSHIP.ir_binding_current(binding))
    }

    /// Host-test fixture for the DMA validator's tests. Not compiled
    /// into any kernel build; current unless `stale`.
    pub fn test_fixture(
        family: FirmwareIommuBackend,
        remapped: u32,
        declared: u32,
        units: &[(u16, u64)],
        stale: bool,
    ) -> Self {
        let mut fixture = Self {
            family,
            remapped,
            declared,
            unit_count: units.len(),
            segments: [0; MAX_DETECTED_IOMMU_UNITS],
            register_bases: [0; MAX_DETECTED_IOMMU_UNITS],
            bindings: [UNBOUND_UNIT; MAX_DETECTED_IOMMU_UNITS],
            fixture_current: Some(!stale),
        };
        for (index, &(segment, register_base)) in units.iter().enumerate() {
            fixture.segments[index] = segment;
            fixture.register_bases[index] = register_base;
        }
        fixture
    }
}

/// Mint [`OsRemappedInterrupts`] for the complete declared VT-d set.
///
/// `owners[i]`, `platforms[i]` and `tokens[i]` must belong to the
/// i-th declared unit in `DeclaredUnits` order. Phase one, with no
/// register access: the set must be complete (no overflow or
/// conflicting repeat), every slice the same length, and every owner
/// live and bound to its unit with a token minted under it at the
/// unit's current IR generation. Phase two re-checks each unit's
/// live registers ([`recheck_vtd_ir_enabled`]). Phase three confirms
/// no binding changed while phase two ran. Any refusal mints
/// nothing; there is no partial evidence.
#[cfg(test)]
pub fn vtd_interrupt_remapping_evidence<P: VtdIrPlatform>(
    owners: &[&VtdUnitOwner],
    platforms: &mut [&mut P],
    tokens: &[&VtdIrEnabled],
    declared: &DeclaredUnits,
) -> Result<OsRemappedInterrupts, IommuError> {
    let mut list = [DeclaredUnit { segment: 0, register_base: 0, physical_address_width: 48 };
        MAX_DETECTED_IOMMU_UNITS];
    let count = materialize_declared(declared, &mut list)?;
    if count == 0 || owners.len() != count || platforms.len() != count || tokens.len() != count {
        return Err(IommuError::DeviceMismatch);
    }
    let mut evidence = OsRemappedInterrupts {
        family: FirmwareIommuBackend::IntelVtd,
        remapped: 0,
        declared: count as u32,
        unit_count: count,
        segments: [0; MAX_DETECTED_IOMMU_UNITS],
        register_bases: [0; MAX_DETECTED_IOMMU_UNITS],
        bindings: [UNBOUND_UNIT; MAX_DETECTED_IOMMU_UNITS],
        #[cfg(test)]
        fixture_current: None,
    };
    for (i, unit) in list[..count].iter().enumerate() {
        let (owner, token) = (owners[i], tokens[i]);
        vtd_owner_binds(owner, &*platforms[i], *unit)?;
        // The owner is this unit's (above) and the token this
        // owner's, so the token's base and segment are the unit's.
        token_binds(owner, token)?;
        evidence.segments[i] = unit.segment;
        evidence.register_bases[i] = unit.register_base;
        evidence.bindings[i] =
            UnitBinding { slot: owner.slot, epoch: owner.epoch, generation: token.generation };
    }
    for (i, unit) in list[..count].iter().enumerate() {
        recheck_vtd_ir_enabled(owners[i], &mut *platforms[i], *unit, tokens[i])?;
        evidence.remapped += 1;
    }
    if !evidence.bindings[..count].iter().all(|b| VTD_OWNERSHIP.ir_binding_current(b)) {
        return Err(IommuError::BasesVerificationFailed);
    }
    Ok(evidence)
}

#[cfg(test)]
#[path = "vtd_ir_runtime_tests.rs"]
mod tests;
