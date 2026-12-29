//! Fail-closed IOMMU capability validation, bounded MMIO access, and
//! translation-table preparation. No production path maps or accesses IOMMU
//! registers, and no table is published.

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
use core::sync::atomic::{AtomicBool, AtomicU64};
use core::sync::atomic::{Ordering, fence};
use core::{marker::PhantomData, ptr::NonNull};
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
use crate::dma_protection::{DetachTarget, DmaPermissions as PolicyPermissions, InvalidationKind, InvalidationRequest, IommuFamily, PciDevice};
#[cfg(any(test, vtd_driver_proof, feature = "qemu-iommu-smoke"))]
use crate::dma_protection::DomainIdReleased;

const PAGE_SIZE: u64 = 4096;
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const ENTRY_PRESENT: u64 = 1;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const ENTRY_READ: u64 = 1;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const ENTRY_WRITE: u64 = 2;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const SL_PERMISSIONS: u64 = ENTRY_READ | ENTRY_WRITE;
const VTD_MIN_REGISTER_WINDOW: u64 = 0x1000;
const AMDVI_MIN_REGISTER_WINDOW: u64 = 0x2040;
const MMIO_PAGE_SIZE: usize = PAGE_SIZE as usize;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_BYTES: usize = 32;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTES_PER_PAGE: usize = MMIO_PAGE_SIZE / AMDVI_DTE_BYTES;
#[cfg(any(test, amdvi_unit))]
const AMDVI_COMMAND_BYTES: usize = 16;
#[cfg(any(test, amdvi_unit))]
const AMDVI_COMMANDS_PER_PAGE: usize = MMIO_PAGE_SIZE / AMDVI_COMMAND_BYTES;
#[cfg(any(test, amdvi_unit))]
const AMDVI_COMMAND_BUFFER_LENGTH_SHIFT: u32 = 56;
#[cfg(any(test, amdvi_unit))]
const AMDVI_COMMAND_INVALIDATE_DEVICE_TABLE: u64 = 0x2 << 60;
#[cfg(any(test, amdvi_unit))]
const AMDVI_COMMAND_COMPLETION_WAIT: u64 = 0x1 << 60;
#[cfg(any(test, amdvi_unit))]
const AMDVI_COMMAND_INVALIDATE_IOMMU_PAGES: u64 = 0x3 << 60;
#[cfg(any(test, amdvi_unit))]
const AMDVI_INVALIDATE_SIZE: u64 = 1;
#[cfg(any(test, amdvi_unit))]
const AMDVI_INVALIDATE_PDE: u64 = 1 << 1;
#[cfg(any(test, amdvi_unit))]
const AMDVI_EVENT_BYTES: usize = 16;
#[cfg(any(test, amdvi_unit))]
const AMDVI_EVENTS_PER_PAGE: usize = MMIO_PAGE_SIZE / AMDVI_EVENT_BYTES;
#[cfg(any(test, amdvi_unit))]
const AMDVI_EVENT_LOG_LENGTH_SHIFT: u32 = 56;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_VALID: u64 = 1;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_TRANSLATION_VALID: u64 = 1 << 1;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_MODE_4_LEVEL: u64 = 4 << 9;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_READ: u64 = 1 << 61;
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_WRITE: u64 = 1 << 62;
/// Device-table entry word 0 that blocks a device (ADR-0156): V=1 and
/// TV=1 with paging mode 0 and IR=IW=0, so the IOMMU translates nothing
/// and permits neither read nor write. Cross-checked against Linux
/// v6.12 `clear_dte_entry` (data[0] = DTE_FLAG_V | DTE_FLAG_TV) and QEMU
/// 8.2.2 `amdvi_page_walk` (TV=1, mode 0: permissions from IR/IW only).
/// V=0 is never used to detach: QEMU 8.2.2 `amdvi_do_translate` passes a
/// V=0 device through untranslated with read and write allowed.
#[cfg(any(test, amdvi_unit))]
const AMDVI_DTE_BLOCKED: u64 = AMDVI_DTE_VALID | AMDVI_DTE_TRANSLATION_VALID;

/// Word 2 (interrupt remapping) of a device-table entry this OS
/// wrote: zero, or exactly what `set_interrupt_table` writes (ADR-0177:
/// IV=1, IntCtl=remap, a 128-byte aligned table root inside
/// `physical_width`, a length field of at most 9, every pass-through
/// and reserved bit clear).
#[cfg(any(test, amdvi_unit))]
fn amdvi_interrupt_word_ok(word2: u64, physical_width: u8) -> bool {
    word2 == 0
        || crate::amdvi_ir::amdvi_dte_interrupt_readback(word2)
            .is_some_and(|(table, _)| physical_width < 64 && table >> physical_width == 0)
}

/// The four words are exactly the blocking entry: V|TV in word 0, no
/// domain id, word 3 zero, and word 2 either zero or an interrupt
/// table this OS wrote.
#[cfg(any(test, amdvi_unit))]
fn amdvi_blocked_words(entry: &[u64], physical_width: u8) -> bool {
    entry.len() == 4
        && entry[0] == AMDVI_DTE_BLOCKED
        && entry[1] == 0
        && amdvi_interrupt_word_ok(entry[2], physical_width)
        && entry[3] == 0
}

/// The four words are exactly what `install_translation` writes: V, TV,
/// mode 4, a table-page root inside `physical_width`, at least one of
/// IR/IW and no other word-0 bit; a non-zero domain id alone in word 1;
/// word 2 zero or an interrupt table this OS wrote; word 3 zero.
#[cfg(any(test, amdvi_unit))]
fn amdvi_installed_translation_words(entry: &[u64], physical_width: u8) -> bool {
    let word0 = entry[0];
    let flags = AMDVI_DTE_VALID | AMDVI_DTE_TRANSLATION_VALID | AMDVI_DTE_MODE_4_LEVEL;
    let permissions = word0 & (AMDVI_DTE_READ | AMDVI_DTE_WRITE);
    let root = word0 & !(flags | AMDVI_DTE_READ | AMDVI_DTE_WRITE);
    entry.len() == 4
        && word0 & flags == flags
        && permissions != 0
        && validate_table_page(root, physical_width).is_ok()
        && entry[1] != 0
        && entry[1] <= u64::from(u16::MAX)
        && amdvi_interrupt_word_ok(entry[2], physical_width)
        && entry[3] == 0
}

// Only the kernel's unit probes read it; the host fakes model no version.
#[cfg(not(test))]
pub const VTD_REG_VERSION: u64 = 0x0000;
pub const VTD_REG_CAP: u64 = 0x0008;
pub const VTD_REG_ECAP: u64 = 0x0010;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof, feature = "vtd-ir-smoke"))]
pub const VTD_REG_GCMD: u64 = 0x0018;
pub const VTD_REG_GSTS: u64 = 0x001c;
pub const VTD_REG_RTADDR: u64 = 0x0020;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub const VTD_REG_CCMD: u64 = 0x0028;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof, feature = "vtd-ir-smoke"))]
pub const VTD_REG_FSTS: u64 = 0x0034;

#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_DEVICE_TABLE_BASE: u64 = 0x0000;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_COMMAND_BUFFER_BASE: u64 = 0x0008;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_EVENT_LOG_BASE: u64 = 0x0010;
pub const AMDVI_REG_CONTROL: u64 = 0x0018;
// 0x0020 and 0x0028 hold the exclusion range base and limit. A device
// reaches that range untranslated, so WolfOS never programs it.
pub const AMDVI_REG_EXTENDED_FEATURES: u64 = 0x0030;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_COMMAND_BUFFER_HEAD: u64 = 0x2000;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_COMMAND_BUFFER_TAIL: u64 = 0x2008;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_EVENT_LOG_HEAD: u64 = 0x2010;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_REG_EVENT_LOG_TAIL: u64 = 0x2018;
pub const AMDVI_REG_STATUS: u64 = 0x2020;
/// Control register EventLogEn (AMD IOMMU specification 48882, 3.4.6).
pub const AMDVI_CONTROL_EVENT_LOG_ENABLE: u64 = 1 << 2;
/// Control register CmdBufEn (AMD IOMMU specification 48882, 3.4.6).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_CONTROL_COMMAND_BUFFER_ENABLE: u64 = 1 << 12;
/// The only CONTROL bits beyond IommuEn a runtime enable may set
/// via `extra_control_bits`: command-buffer and event-log enable,
/// each requiring its buffer published by the caller first.
#[cfg(any(test, amdvi_unit))]
const AMDVI_EXTRA_CONTROL_BITS_MASK: u64 =
    AMDVI_CONTROL_COMMAND_BUFFER_ENABLE | AMDVI_CONTROL_EVENT_LOG_ENABLE;
/// Status register EventOverflow; any lost event invalidates a proof.
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_STATUS_EVENT_OVERFLOW: u64 = 1;
/// Status register EventLogRun.
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_STATUS_EVENT_LOG_RUNNING: u64 = 1 << 3;
/// Status register CmdBufRun (AMD IOMMU specification 48882,
/// STATUS register; same encoding the AMD-Vi QEMU smoke has
/// poll-verified against QEMU hardware since its introduction).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_STATUS_COMMAND_BUFFER_RUNNING: u64 = 1 << 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IommuError {
    InvalidRegisterBase,
    InvalidPhysicalAddressWidth,
    InvalidRegisterVersion,
    UnsupportedGuestWidth,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    InvalidDevice,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    InvalidDomain,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    InvalidPage,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    InvalidPermissions,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    TableFull,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    EntryAlreadyPresent,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    MappingMismatch,
    #[cfg(any(test, amdvi_unit))]
    InvalidEventRecord,
    #[cfg(any(test, amdvi_unit))]
    InvalidEventTail,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    ForeignTable,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    CorruptTable,
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    DeviceMismatch,
    InvalidMmioMapping,
    RegisterOutOfRange,
    MisalignedRegisterAccess,
    UnresponsiveRegisters,
    /// A runtime enable producer found the unit already enabled in
    /// its fresh before-snapshot (firmware or a prior OS write), so
    /// no OS transition can be claimed for it.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    UnitAlreadyEnabled,
    /// The bounded enable poll exhausted its budget without the
    /// hardware readback showing the unit enabled.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    EnableTimeout,
    /// Caller supplied a zero poll budget for a runtime enable.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    InvalidPollBudget,
    /// Caller asked a runtime enable to set CONTROL bits outside
    /// the allowlisted enable-class mask.
    #[cfg(any(test, amdvi_unit))]
    InvalidControlBits,
    /// AMD-Vi base registers did not read back equal to the
    /// published words (at publish time or at enable re-check), or
    /// a bases token is stale for its owner/generation.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    BasesVerificationFailed,
    /// Another [`AmdViUnitOwner`] currently holds the unit (claims
    /// never wait), or an owner's global record no longer names it.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    UnitBusy,
    /// The unit's owner was dropped while published frames may
    /// still be visible to it; it can never be claimed again.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    UnitOwnershipPoisoned,
    /// A publication generation or owner epoch reached its limit;
    /// the counter is now terminal and never wraps.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    PublicationGenerationExhausted,
    /// Shutdown readbacks did not show the unit stopped with its
    /// original registers restored; frames must stay pinned.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    ShutdownNotVerified,
    /// ECAP does not report both queued invalidation and interrupt
    /// remapping, so no remapping table can be published.
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    InterruptRemappingUnsupported,
    /// The invalidation queue reported an error (FSTS.IQE) or its
    /// head did not reach the submitted tail.
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    InvalidationQueueError,
}

/// Backend family advertised by structurally validated ACPI tables.
/// A family selection carries no device-scope or register authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirmwareIommuBackend {
    Unavailable,
    IntelVtd,
    AmdVi,
    Ambiguous,
}

impl FirmwareIommuBackend {
    pub const fn from_acpi(dmar_units: Option<usize>, ivrs_units: Option<usize>) -> Self {
        match (dmar_units, ivrs_units) {
            (Some(_), Some(_)) => Self::Ambiguous,
            (Some(1..), None) => Self::IntelVtd,
            (None, Some(1..)) => Self::AmdVi,
            _ => Self::Unavailable,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::IntelVtd => "intel_vtd",
            Self::AmdVi => "amd_vi",
            Self::Ambiguous => "ambiguous",
        }
    }
}

/// VT-d Global Status TES: firmware left DMA remapping switched on.
pub const VTD_GSTS_TRANSLATION_ENABLED: u32 = 1 << 31;
/// VT-d Global Status RTPS: a root-table pointer has been set.
/// (Same bit the VT-d QEMU smoke polls after setting RTADDR.)
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub const VTD_GSTS_ROOT_TABLE_SET: u32 = 1 << 30;
/// VT-d Global Command TE: written to request translation enable;
/// the matching GSTS TE bit is the readback. (Same encoding the
/// VT-d QEMU smoke writes after publishing the root table.)
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
pub const VTD_GCMD_TRANSLATION_ENABLE: u32 = 1 << 31;
/// AMD-Vi Control IommuEn: firmware left the unit switched on.
pub const AMDVI_CONTROL_IOMMU_ENABLE: u64 = 1;
const AMDVI_EFR_HATS_SHIFT: u32 = 10;
const AMDVI_EFR_HATS_MASK: u64 = 0b11;
/// Units probed at boot. A platform declaring more fails closed rather than
/// silently leaving some units unverified.
pub const MAX_DETECTED_IOMMU_UNITS: usize = 16;

/// Read-only AMD-Vi register snapshot taken during boot detection. AMD-Vi
/// exposes no MMIO version register, so the unit is validated from its
/// register window, the Extended Feature Register and the live status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmdViUnitState {
    pub register_base: u64,
    pub segment: u16,
    pub extended_features: u64,
    /// Highest host page-table depth the unit walks (4, 5 or 6).
    pub host_translation_levels: u8,
    pub firmware_enabled: bool,
    /// CONTROL EventLogEn as read back: the event log is currently
    /// enabled in hardware. Like `firmware_enabled` this is
    /// present state at snapshot time, not proof of who enabled it.
    pub event_log_enabled: bool,
}

impl AmdViUnitState {
    pub fn from_snapshot(
        register_base: u64,
        physical_address_width: u8,
        segment: u16,
        extended_features: u64,
        control: u64,
        status: u64,
    ) -> Result<Self, IommuError> {
        validate_register_window(
            register_base,
            physical_address_width,
            AMDVI_MIN_REGISTER_WINDOW,
        )?;
        // All-ones reads mean nothing decoded the aperture (master abort).
        if extended_features == u64::MAX || control == u64::MAX || status == u64::MAX {
            return Err(IommuError::UnresponsiveRegisters);
        }
        let hats = (extended_features >> AMDVI_EFR_HATS_SHIFT) & AMDVI_EFR_HATS_MASK;
        if hats == AMDVI_EFR_HATS_MASK {
            return Err(IommuError::UnsupportedGuestWidth);
        }
        Ok(Self {
            register_base,
            segment,
            extended_features,
            host_translation_levels: 4 + hats as u8,
            firmware_enabled: control & AMDVI_CONTROL_IOMMU_ENABLE != 0,
            event_log_enabled: control & AMDVI_CONTROL_EVENT_LOG_ENABLE != 0,
        })
    }
}

/// One firmware-declared register window of the selected family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeclaredUnit {
    pub segment: u16,
    pub register_base: u64,
    /// Address width the register window must fit in: DMAR HAW + 1 for
    /// VT-d, CPU MAXPHYADDR for AMD-Vi.
    pub physical_address_width: u8,
}

/// Bounded list of declared units. AMD IVRS legitimately lists one unit in
/// several IVHD block types, so IVRS repeats of a register window merge into
/// one unit. DMAR has no such rule: a repeated DRHD is a firmware conflict
/// and makes the backend not ready.
pub struct DeclaredUnits {
    units: [Option<DeclaredUnit>; MAX_DETECTED_IOMMU_UNITS],
    count: usize,
    overflow: bool,
    merge_repeats: bool,
    conflicting_repeats: usize,
}

impl DeclaredUnits {
    /// Units from DMAR; a repeated register window is a conflict.
    pub const fn dmar() -> Self {
        Self::new(false)
    }

    /// Units from IVRS; IVHD blocks naming one register window merge.
    pub const fn ivrs() -> Self {
        Self::new(true)
    }

    const fn new(merge_repeats: bool) -> Self {
        Self {
            units: [None; MAX_DETECTED_IOMMU_UNITS],
            count: 0,
            overflow: false,
            merge_repeats,
            conflicting_repeats: 0,
        }
    }

    pub fn push(&mut self, unit: DeclaredUnit) {
        if self.units[..self.count]
            .iter()
            .flatten()
            .any(|known| known.segment == unit.segment && known.register_base == unit.register_base)
        {
            if !self.merge_repeats {
                self.conflicting_repeats = self.conflicting_repeats.saturating_add(1);
            }
            return;
        }
        if self.count == MAX_DETECTED_IOMMU_UNITS {
            self.overflow = true;
            return;
        }
        self.units[self.count] = Some(unit);
        self.count += 1;
    }

    /// Declared count; one past the bound when firmware listed too many.
    pub const fn declared(&self) -> usize {
        if self.overflow {
            MAX_DETECTED_IOMMU_UNITS + 1
        } else {
            self.count
        }
    }

    /// Repeated DMAR register windows; any makes the backend not ready.
    pub const fn conflicting_repeats(&self) -> usize {
        self.conflicting_repeats
    }

    pub fn iter(&self) -> impl Iterator<Item = DeclaredUnit> + '_ {
        self.units[..self.count].iter().flatten().copied()
    }
}

/// Boot-time detection result for the selected backend family. Only a
/// complete, fully verified set of units is reported ready; anything else is
/// a fail-closed "DMA isolation unavailable" outcome, never a partial one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IommuDetection {
    backend: FirmwareIommuBackend,
    declared: usize,
    verified: usize,
    rejected: usize,
    firmware_enabled: usize,
    /// What each verified unit's registers read at detection (ADR-0319),
    /// in verification order.
    live: [Option<LiveUnit>; MAX_DETECTED_IOMMU_UNITS],
}

/// The live state of one verified remapping unit, as its registers read
/// during boot detection (ADR-0319). Present state only: it says nothing
/// about who enabled translation or what the unit's tables hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveUnit {
    pub segment: u16,
    pub register_base: u64,
    pub state: LiveUnitState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveUnitState {
    /// Global status and root table address register words, and the
    /// physical address width the unit's tables must fit in.
    Vtd { gsts: u32, rtaddr: u64, address_width: u8 },
    /// CONTROL IommuEn as read back.
    AmdVi { translation_enabled: bool },
}

impl IommuDetection {
    pub const fn new(backend: FirmwareIommuBackend, declared: usize) -> Self {
        Self {
            backend,
            declared,
            verified: 0,
            rejected: 0,
            firmware_enabled: 0,
            live: [None; MAX_DETECTED_IOMMU_UNITS],
        }
    }

    /// Keep what a verified unit's registers read (ADR-0319). Units past
    /// the detection bound are not kept; detection is then not ready.
    pub fn record_live(&mut self, unit: LiveUnit) {
        if let Some(slot) = self.live.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(unit);
        }
    }

    /// The live state of the verified unit at `register_base` on
    /// `segment`, if detection verified one there.
    pub fn live_unit(&self, segment: u16, register_base: u64) -> Option<LiveUnit> {
        self.live
            .iter()
            .flatten()
            .find(|unit| unit.segment == segment && unit.register_base == register_base)
            .copied()
    }

    /// Whether units of the selected family should be probed at all.
    pub const fn should_probe(&self) -> bool {
        matches!(
            self.backend,
            FirmwareIommuBackend::IntelVtd | FirmwareIommuBackend::AmdVi
        ) && self.declared > 0
            && self.declared <= MAX_DETECTED_IOMMU_UNITS
    }

    pub fn record_verified(&mut self, firmware_enabled: bool) {
        self.verified = self.verified.saturating_add(1);
        if firmware_enabled {
            self.firmware_enabled = self.firmware_enabled.saturating_add(1);
        }
    }

    pub fn record_rejected(&mut self) {
        self.rejected = self.rejected.saturating_add(1);
    }

    pub const fn backend(&self) -> FirmwareIommuBackend {
        self.backend
    }

    pub const fn declared(&self) -> usize {
        self.declared
    }

    pub const fn verified(&self) -> usize {
        self.verified
    }

    pub const fn rejected(&self) -> usize {
        self.rejected
    }

    pub const fn firmware_enabled(&self) -> usize {
        self.firmware_enabled
    }

    pub const fn ready(&self) -> bool {
        self.should_probe() && self.rejected == 0 && self.verified == self.declared
    }

    /// Stable reason for the serial log; "ok" only when `ready()`.
    pub const fn reason(&self) -> &'static str {
        match self.backend {
            FirmwareIommuBackend::Unavailable => "no_iommu_units",
            FirmwareIommuBackend::Ambiguous => "ambiguous_firmware",
            _ if self.declared == 0 => "no_units",
            _ if self.declared > MAX_DETECTED_IOMMU_UNITS => "too_many_units",
            _ if self.rejected != 0 => "unit_rejected",
            _ if self.verified != self.declared => "unit_unprobed",
            _ => "ok",
        }
    }
}

/// A bounded exclusive view of an already-installed UC device mapping.
///
/// This object does not create page tables. The mapping must remain valid for
/// `'a`, be supervisor-only, non-executable and uncached, cover exactly the
/// reported physical register aperture without extending into unrelated
/// resources, and have no cacheable or writable aliases. The caller must also
/// ensure no other CPU or device-facing code
/// accesses the mapping concurrently.
pub struct IommuMmioWindow<'a> {
    virtual_base: NonNull<u8>,
    /// Read back only by the QEMU translation proofs' register identity
    /// checks; detection keeps the declared unit base itself.
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    physical_base: u64,
    mapped_bytes: usize,
    _exclusive_mapping: PhantomData<&'a mut [u8]>,
}

impl<'a> IommuMmioWindow<'a> {
    /// Wrap an MMIO aperture which has already been safely mapped.
    ///
    /// # Safety
    /// `virtual_base..virtual_base + mapped_bytes` must be a live, exclusively
    /// owned mapping of device MMIO at `physical_base`, with the attributes
    /// documented on [`IommuMmioWindow`]. It must remain mapped and exclusive
    /// for the returned lifetime.
    pub unsafe fn from_mapped(
        virtual_base: NonNull<u8>,
        physical_base: u64,
        mapped_bytes: usize,
    ) -> Result<Self, IommuError> {
        let virtual_address = virtual_base.as_ptr() as usize;
        if physical_base == 0
            || physical_base & (PAGE_SIZE - 1) != 0
            || virtual_address & (MMIO_PAGE_SIZE - 1) != 0
            || mapped_bytes < MMIO_PAGE_SIZE
            || mapped_bytes & (MMIO_PAGE_SIZE - 1) != 0
            || u64::try_from(mapped_bytes)
                .ok()
                .and_then(|bytes| bytes.checked_sub(1))
                .and_then(|span| physical_base.checked_add(span))
                .is_none()
        {
            return Err(IommuError::InvalidMmioMapping);
        }
        Ok(Self {
            virtual_base,
            #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
            physical_base,
            mapped_bytes,
            _exclusive_mapping: PhantomData,
        })
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    pub const fn physical_base(&self) -> u64 {
        self.physical_base
    }

    #[cfg(test)]
    pub const fn mapped_bytes(&self) -> usize {
        self.mapped_bytes
    }

    fn register_ptr<T>(&mut self, offset: u64) -> Result<*mut T, IommuError> {
        let width = core::mem::size_of::<T>();
        let offset = usize::try_from(offset).map_err(|_| IommuError::RegisterOutOfRange)?;
        let end = offset
            .checked_add(width)
            .ok_or(IommuError::RegisterOutOfRange)?;
        if end > self.mapped_bytes {
            return Err(IommuError::RegisterOutOfRange);
        }
        let address = (self.virtual_base.as_ptr() as usize)
            .checked_add(offset)
            .ok_or(IommuError::RegisterOutOfRange)?;
        if address & (core::mem::align_of::<T>() - 1) != 0 {
            return Err(IommuError::MisalignedRegisterAccess);
        }
        // SAFETY: the constructor guarantees a live mapping of mapped_bytes,
        // and the checked range proves this register is entirely within it.
        Ok(unsafe { self.virtual_base.as_ptr().add(offset).cast::<T>() })
    }

    pub fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        let register = self.register_ptr::<u32>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        let value = unsafe { register.read_volatile() };
        fence(Ordering::SeqCst);
        Ok(u32::from_le(value))
    }

    pub fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        let register = self.register_ptr::<u64>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        let value = unsafe { register.read_volatile() };
        fence(Ordering::SeqCst);
        Ok(u64::from_le(value))
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof, feature = "vtd-ir-smoke"))]
    pub fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        let register = self.register_ptr::<u32>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        unsafe { register.write_volatile(value.to_le()) };
        fence(Ordering::SeqCst);
        Ok(())
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof, feature = "vtd-ir-smoke"))]
    pub fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        let register = self.register_ptr::<u64>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        unsafe { register.write_volatile(value.to_le()) };
        fence(Ordering::SeqCst);
        Ok(())
    }
}

fn validate_register_window(base: u64, width: u8, window: u64) -> Result<(), IommuError> {
    if !(32..=52).contains(&width) {
        return Err(IommuError::InvalidPhysicalAddressWidth);
    }
    if base == 0 || base & (PAGE_SIZE - 1) != 0 {
        return Err(IommuError::InvalidRegisterBase);
    }
    let end = base
        .checked_add(window - 1)
        .ok_or(IommuError::InvalidRegisterBase)?;
    if end >= (1_u64 << width) {
        return Err(IommuError::InvalidRegisterBase);
    }
    Ok(())
}

/// Read-only snapshot of Intel VT-d registers. Construction validates the
/// described unit but does not touch MMIO or enable translation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VtdCapabilities {
    pub register_base: u64,
    pub major_version: u8,
    pub minor_version: u8,
    pub maximum_guest_address_width: u8,
    pub supported_adjusted_widths: u8,
    pub domain_count: u32,
    pub interrupt_remapping: bool,
    pub extended_interrupt_mode: bool,
}

impl VtdCapabilities {
    pub fn from_snapshot(
        register_base: u64,
        physical_address_width: u8,
        version: u32,
        cap: u64,
        ecap: u64,
    ) -> Result<Self, IommuError> {
        validate_register_window(
            register_base,
            physical_address_width,
            VTD_MIN_REGISTER_WINDOW,
        )?;
        if version & !0xff != 0 {
            return Err(IommuError::InvalidRegisterVersion);
        }
        let major_version = ((version >> 4) & 0x0f) as u8;
        if major_version == 0 {
            return Err(IommuError::InvalidRegisterVersion);
        }

        // CAP.MGAW encodes the highest address bit, so the supported width
        // is the field value plus one (for example, 47 means 48-bit GPA).
        let maximum_guest_address_width = (((cap >> 16) & 0x3f) as u8) + 1;
        let supported_adjusted_widths = ((cap >> 8) & 0x1f) as u8;
        if maximum_guest_address_width < 48
            || maximum_guest_address_width > physical_address_width
            || supported_adjusted_widths & (1 << 2) == 0
        {
            return Err(IommuError::UnsupportedGuestWidth);
        }

        // CAP.ND encodes 2^(4 + 2 * ND) domain identifiers (VT-d 11.4.2).
        let domain_bits = (cap & 0x7) as u32;
        Ok(Self {
            register_base,
            major_version,
            minor_version: (version & 0x0f) as u8,
            maximum_guest_address_width,
            supported_adjusted_widths,
            domain_count: 1_u32 << (4 + 2 * domain_bits),
            interrupt_remapping: ecap & (1 << 3) != 0,
            extended_interrupt_mode: ecap & (1 << 4) != 0,
        })
    }
}

/// Read-only VT-d Global Status snapshot. The fields report
/// *current* hardware state read back from GSTS bits (TE, RTPS) —
/// the same bits the detection probe and VT-d smoke already poll.
/// They do not prove the OS enabled anything: firmware may have
/// left translation on, which is the `firmware_enabled` state
/// detection records separately. A future `GateCounts` producer
/// must count units this OS enabled by performing the enable
/// operation and observing the transition in readbacks like this.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdUnitState {
    pub register_base: u64,
    pub segment: u16,
    /// GSTS TE: DMA translation is currently enabled in hardware
    /// (may be firmware's doing — see the struct doc).
    pub translation_enabled: bool,
    /// GSTS RTPS: a root-table pointer has been set (likewise
    /// present state only, not proof this OS set it).
    pub root_table_set: bool,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdUnitState {
    pub fn from_snapshot(
        register_base: u64,
        physical_address_width: u8,
        segment: u16,
        gsts: u32,
    ) -> Result<Self, IommuError> {
        validate_register_window(
            register_base,
            physical_address_width,
            VTD_MIN_REGISTER_WINDOW,
        )?;
        // All-ones reads mean nothing decoded the aperture (master abort).
        if gsts == u32::MAX {
            return Err(IommuError::UnresponsiveRegisters);
        }
        Ok(Self {
            register_base,
            segment,
            translation_enabled: gsts & VTD_GSTS_TRANSLATION_ENABLED != 0,
            root_table_set: gsts & VTD_GSTS_ROOT_TABLE_SET != 0,
        })
    }
}

/// Count VT-d units this OS enabled, from present-state snapshots
/// taken immediately before and after the OS's own enable writes.
/// Units pair by `(segment, register_base)`; only a
/// disabled→enabled transition on GSTS TE counts.
/// Firmware-pre-enabled units count toward `declared` only.
/// Reverse transitions (including RTPS regression), unpaired
/// units, and duplicate keys fail closed with `DeviceMismatch`.
/// Returns `(os_enabled, declared)` for `dma_validator::GateCounts`.
/// Interrupt-remapping enablement has no GSTS readback decoded
/// here and remains a separate deferred producer.
///
/// `declared` is the paired-snapshot count, not the ACPI
/// `DeclaredUnits` total: the producer must require key-set
/// equality with `DeclaredUnits` and fresh reads bracketing its
/// own writes — stale or cherry-picked snapshot pairs are
/// indistinguishable to this pure counter.
#[cfg(test)]
pub fn count_vtd_os_enabled(
    before: &[VtdUnitState],
    after: &[VtdUnitState],
) -> Result<(u32, u32), IommuError> {
    if before.len() != after.len() || before.is_empty() {
        return Err(IommuError::DeviceMismatch);
    }
    let declared =
        u32::try_from(before.len()).map_err(|_| IommuError::DeviceMismatch)?;
    for (index, a) in after.iter().enumerate() {
        if after[..index]
            .iter()
            .any(|o| o.segment == a.segment && o.register_base == a.register_base)
        {
            return Err(IommuError::DeviceMismatch);
        }
    }
    let mut enabled = 0u32;
    for (index, b) in before.iter().enumerate() {
        if before[..index]
            .iter()
            .any(|o| o.segment == b.segment && o.register_base == b.register_base)
        {
            return Err(IommuError::DeviceMismatch);
        }
        let a = after
            .iter()
            .find(|a| a.segment == b.segment && a.register_base == b.register_base)
            .ok_or(IommuError::DeviceMismatch)?;
        if b.root_table_set && !a.root_table_set {
            return Err(IommuError::DeviceMismatch);
        }
        match (b.translation_enabled, a.translation_enabled) {
            (false, true) => enabled += 1,
            (true, true) | (false, false) => {}
            (true, false) => return Err(IommuError::DeviceMismatch),
        }
    }
    Ok((enabled, declared))
}

/// Count AMD-Vi units this OS enabled, from present-state
/// snapshots taken immediately before and after the OS's own
/// enable writes. Units pair by `(segment, register_base)`; only
/// a disabled→enabled transition on the IommuEn bit counts.
/// Firmware-pre-enabled units count toward `declared` only.
/// Reverse transitions, unpaired units, duplicate keys, and
/// extended-feature/depth drift between paired snapshots fail
/// closed with `DeviceMismatch`. Returns `(os_enabled,
/// declared)` for `dma_validator::GateCounts`.
///
/// `declared` is the paired-snapshot count, not the ACPI
/// `DeclaredUnits` total: the producer must require key-set
/// equality with `DeclaredUnits` and fresh reads bracketing its
/// own writes — stale or cherry-picked snapshot pairs are
/// indistinguishable to this pure counter.
#[cfg(test)]
pub fn count_amdvi_os_enabled(
    before: &[AmdViUnitState],
    after: &[AmdViUnitState],
) -> Result<(u32, u32), IommuError> {
    if before.len() != after.len() || before.is_empty() {
        return Err(IommuError::DeviceMismatch);
    }
    let declared =
        u32::try_from(before.len()).map_err(|_| IommuError::DeviceMismatch)?;
    for (index, a) in after.iter().enumerate() {
        if after[..index]
            .iter()
            .any(|o| o.segment == a.segment && o.register_base == a.register_base)
        {
            return Err(IommuError::DeviceMismatch);
        }
    }
    let mut enabled = 0u32;
    for (index, b) in before.iter().enumerate() {
        if before[..index]
            .iter()
            .any(|o| o.segment == b.segment && o.register_base == b.register_base)
        {
            return Err(IommuError::DeviceMismatch);
        }
        let a = after
            .iter()
            .find(|a| a.segment == b.segment && a.register_base == b.register_base)
            .ok_or(IommuError::DeviceMismatch)?;
        if a.extended_features != b.extended_features
            || a.host_translation_levels != b.host_translation_levels
        {
            return Err(IommuError::DeviceMismatch);
        }
        match (b.firmware_enabled, a.firmware_enabled) {
            (false, true) => enabled += 1,
            (true, true) | (false, false) => {}
            (true, false) => return Err(IommuError::DeviceMismatch),
        }
    }
    Ok((enabled, declared))
}

/// Register-access seam for the runtime enable operations below.
/// Production passes the bounded [`IommuMmioWindow`]; host tests pass
/// a fake modelling the hardware readback. `register_base` binds the
/// accessor to a declared unit's identity: an accessor over a
/// different aperture must never enable — or be counted as — the
/// declared unit.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub trait IommuUnitRegisters {
    fn register_base(&self) -> u64;
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn read32(&mut self, offset: u64) -> Result<u32, IommuError>;
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError>;
    fn read64(&mut self, offset: u64) -> Result<u64, IommuError>;
    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError>;
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl IommuUnitRegisters for IommuMmioWindow<'_> {
    fn register_base(&self) -> u64 {
        self.physical_base()
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        IommuMmioWindow::read32(self, offset)
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        IommuMmioWindow::write32(self, offset, value)
    }

    fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        IommuMmioWindow::read64(self, offset)
    }

    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        IommuMmioWindow::write64(self, offset, value)
    }
}

/// Reborrow forwarding: producer loops iterate `&mut [&mut R]`, so
/// helpers receive `&mut &mut R`. This impl lets those call sites
/// pass the iterated reference directly; identity and bound
/// semantics are exactly the underlying accessor's.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl<R: IommuUnitRegisters + ?Sized> IommuUnitRegisters for &mut R {
    fn register_base(&self) -> u64 {
        (**self).register_base()
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        (**self).read32(offset)
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        (**self).write32(offset, value)
    }

    fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        (**self).read64(offset)
    }

    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        (**self).write64(offset, value)
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
fn check_unit_identity<R: IommuUnitRegisters>(
    regs: &R,
    unit: DeclaredUnit,
) -> Result<(), IommuError> {
    if regs.register_base() != unit.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(())
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn snapshot_vtd<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
) -> Result<VtdUnitState, IommuError> {
    let gsts = regs.read32(VTD_REG_GSTS)?;
    VtdUnitState::from_snapshot(
        unit.register_base,
        unit.physical_address_width,
        unit.segment,
        gsts,
    )
}

/// Fresh AMD-Vi snapshot plus the raw CONTROL and STATUS words
/// it was decoded from, so an enable write can preserve every
/// other live bit from the same read sequence instead of
/// re-reading racily, and publication checks can verify the
/// engines are quiescent from that same sequence.
#[cfg(any(test, amdvi_unit))]
fn snapshot_amdvi<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
) -> Result<(AmdViUnitState, u64, u64), IommuError> {
    let extended_features = regs.read64(AMDVI_REG_EXTENDED_FEATURES)?;
    let control = regs.read64(AMDVI_REG_CONTROL)?;
    let status = regs.read64(AMDVI_REG_STATUS)?;
    let state = AmdViUnitState::from_snapshot(
        unit.register_base,
        unit.physical_address_width,
        unit.segment,
        extended_features,
        control,
        status,
    )?;
    // A lost event invalidates any proof built on this unit's
    // readbacks (see `AMDVI_STATUS_EVENT_OVERFLOW`). Checked after
    // the decode so an all-ones aperture still reports
    // `UnresponsiveRegisters`.
    if status & AMDVI_STATUS_EVENT_OVERFLOW != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    Ok((state, control, status))
}

/// Publication quiescence for AMD-Vi bases, from one fresh
/// snapshot sequence: the unit must be disabled (distinct
/// `UnitAlreadyEnabled` error), no enable-class CONTROL bit may
/// be set (command-buffer/event-log enables count even before
/// their Run status bits rise), no engine may be running, and
/// all four ring head/tail registers must read zero. Publish
/// calls this before writing bases and again after the write
/// readbacks, so a unit that starts translating or running an
/// engine mid-publish fails closed instead of minting a token.
#[cfg(any(test, amdvi_unit))]
fn amdvi_require_publish_quiescent<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
) -> Result<(), IommuError> {
    let (state, control, status) = snapshot_amdvi(regs, unit)?;
    if state.firmware_enabled {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    if control & AMDVI_EXTRA_CONTROL_BITS_MASK != 0
        || status & (AMDVI_STATUS_COMMAND_BUFFER_RUNNING | AMDVI_STATUS_EVENT_LOG_RUNNING) != 0
    {
        return Err(IommuError::DeviceMismatch);
    }
    if regs.read64(AMDVI_REG_COMMAND_BUFFER_HEAD)? != 0
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_TAIL)? != 0
        || regs.read64(AMDVI_REG_EVENT_LOG_HEAD)? != 0
        || regs.read64(AMDVI_REG_EVENT_LOG_TAIL)? != 0
    {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(())
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn poll_vtd_enabled<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
    before: VtdUnitState,
    max_polls: usize,
) -> Result<VtdUnitState, IommuError> {
    // Two consecutive enabled readbacks are required: a single
    // glitch/toggle read must never mint a transition. Callers
    // must budget for the settle reads.
    let mut stable = 0usize;
    for _ in 0..max_polls {
        let after = snapshot_vtd(regs, unit)?;
        if after.translation_enabled {
            if before.root_table_set && !after.root_table_set {
                return Err(IommuError::DeviceMismatch);
            }
            stable += 1;
            if stable >= 2 {
                return Ok(after);
            }
        } else {
            stable = 0;
        }
        core::hint::spin_loop();
    }
    Err(IommuError::EnableTimeout)
}

#[cfg(any(test, amdvi_unit))]
fn poll_amdvi_enabled<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
    before: AmdViUnitState,
    before_control: u64,
    required_bits: u64,
    max_polls: usize,
) -> Result<AmdViUnitState, IommuError> {
    // Two consecutive enabled readbacks are required (see
    // `poll_vtd_enabled`). Success also requires every requested
    // enable bit read back set, and every CONTROL bit that was
    // live in the before snapshot still set — a unit silently
    // dropping CmdBufEn/EventLogEn or clearing preserved bits
    // fails closed instead of minting counts.
    let mut stable = 0usize;
    for _ in 0..max_polls {
        let (after, control, _status) = snapshot_amdvi(regs, unit)?;
        if after.extended_features != before.extended_features
            || after.host_translation_levels != before.host_translation_levels
        {
            return Err(IommuError::DeviceMismatch);
        }
        if before_control & !control != 0 {
            return Err(IommuError::DeviceMismatch);
        }
        if after.firmware_enabled && control & required_bits == required_bits {
            stable += 1;
            if stable >= 2 {
                return Ok(after);
            }
        } else {
            stable = 0;
        }
        core::hint::spin_loop();
    }
    Err(IommuError::EnableTimeout)
}

/// Enable one VT-d unit as an OS operation: verify the accessor is
/// bound to this exact declared unit, take a fresh GSTS snapshot,
/// refuse firmware-pre-enabled units without writing, write GCMD
/// TE, then bounded-poll GSTS until TE reads back on two
/// consecutive polls. Returns the verified after-snapshot.
///
/// Precondition (caller-owned): the root table this enable makes
/// live must already be published via RTADDR. This operation writes
/// only the enable command; it publishes no tables. A zero
/// `max_polls` fails before any access. On timeout the write has
/// already been issued — the hardware may still complete the
/// enable later — so callers must treat the whole enable set as
/// failed and keep DMA denied.
///
/// Restricted to host tests: it binds no root table. Every other
/// VT-d enable goes through [`enable_vtd_unit_os_after_root_verified`]
/// or [`enable_vtd_units_os_verified`] (ADR-0119), including the
/// VT-d QEMU acceptance smoke.
#[cfg(test)]
pub fn enable_vtd_unit_os<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
    max_polls: usize,
) -> Result<VtdUnitState, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    check_unit_identity(regs, unit)?;
    let before = snapshot_vtd(regs, unit)?;
    if before.translation_enabled {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    regs.write32(VTD_REG_GCMD, VTD_GCMD_TRANSLATION_ENABLE)?;
    poll_vtd_enabled(regs, unit, before, max_polls)
}

/// Unguarded single-unit AMD-Vi enable, kept for host tests of the
/// enable core only. Production code cannot reach it: every
/// non-test enable must go through
/// [`enable_amdvi_unit_os_after_bases_verified`] (one unit) or
/// [`enable_amdvi_units_os`] (the complete declared set), both of
/// which require exclusive [`AmdViUnitOwner`]s and sealed
/// [`AmdViBasesVerified`] tokens.
///
/// Verifies the accessor is bound to this exact declared unit,
/// takes a fresh EFR/CONTROL/STATUS snapshot, refuses
/// firmware-pre-enabled units without writing, then writes CONTROL
/// with IommuEn set on top of the freshly read word (every other
/// live bit preserved exactly). `extra_control_bits` may add only
/// the allowlisted enable-class bits; anything else refuses with
/// `InvalidControlBits` before any access. Bounded-polls CONTROL
/// readbacks until IommuEn and every requested bit read back set
/// on two consecutive reads. A zero `max_polls` fails before any
/// access.
#[cfg(test)]
fn enable_amdvi_unit_os<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
    extra_control_bits: u64,
    max_polls: usize,
) -> Result<AmdViUnitState, IommuError> {
    enable_amdvi_unit_os_gated(regs, unit, extra_control_bits, max_polls, None)
}

/// Shared core of the AMD-Vi enable operations. When `gate` names
/// an owner and a sealed bases token, the owner's live ownership
/// record, the token's owner epoch and publication generation,
/// and the three live base readbacks are re-verified immediately
/// before the CONTROL write. The check+write is serialized
/// against publish, revoke and every other enable for the unit by
/// construction rather than by a documented calling convention:
/// all of those operations require `&mut AmdViUnitOwner`, the
/// owner is unique per unit (see [`claim_amdvi_unit`]), and the
/// gated callers hold that exclusive borrow across this call.
#[cfg(any(test, amdvi_unit))]
fn enable_amdvi_unit_os_gated<R: IommuUnitRegisters>(
    regs: &mut R,
    unit: DeclaredUnit,
    extra_control_bits: u64,
    max_polls: usize,
    gate: Option<(&AmdViUnitOwner, &AmdViBasesVerified)>,
) -> Result<AmdViUnitState, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if extra_control_bits & !AMDVI_EXTRA_CONTROL_BITS_MASK != 0 {
        return Err(IommuError::InvalidControlBits);
    }
    check_unit_identity(regs, unit)?;
    let (before, control, _status) = snapshot_amdvi(regs, unit)?;
    if before.firmware_enabled {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    if let Some((owner, token)) = gate {
        amdvi_owner_is_live(owner)?;
        amdvi_token_binds(owner, token)?;
        if regs.read64(AMDVI_REG_DEVICE_TABLE_BASE) != Ok(token.device_table_base)
            || regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE) != Ok(token.command_buffer_base)
            || regs.read64(AMDVI_REG_EVENT_LOG_BASE) != Ok(token.event_log_base)
        {
            return Err(IommuError::BasesVerificationFailed);
        }
    }
    let required_bits = AMDVI_CONTROL_IOMMU_ENABLE | extra_control_bits;
    regs.write64(AMDVI_REG_CONTROL, control | required_bits)?;
    poll_amdvi_enabled(regs, unit, before, control, required_bits, max_polls)
}

/// Per-family unit ownership and publication state.
///
/// Slots are keyed by register base. A slot is claimed the first
/// time a unit is owned and is never freed or re-keyed, so its
/// publication generation and owner epoch stay monotonic for the
/// life of the kernel (freeing a slot would restart its counters
/// at zero and let an old token match again). `register_base == 0`
/// marks an unclaimed slot (validated register bases are never
/// zero). AMD-Vi and VT-d keep separate tables, so a token of one
/// family can never be checked against the other's state.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
struct UnitOwnershipTable {
    bases: [AtomicU64; MAX_DETECTED_IOMMU_UNITS],
    /// Publication generation per slot. Monotonic and never wraps:
    /// publishes mint values in `1..=OWNERSHIP_COUNTER_LIMIT`,
    /// revokes and owner hand-offs advance it saturating, and
    /// `u64::MAX` is a terminal value no token ever carries (see
    /// [`mint_ownership_counter`]).
    generations: [AtomicU64; MAX_DETECTED_IOMMU_UNITS],
    /// Exclusive ownership flag per slot (see [`Self::claim`]).
    owned: [AtomicBool; MAX_DETECTED_IOMMU_UNITS],
    /// Owner epoch per slot: minted on every claim with the same
    /// non-wrapping rule as generations, so a token minted under one
    /// owner never satisfies a later owner of the same unit.
    epochs: [AtomicU64; MAX_DETECTED_IOMMU_UNITS],
    /// Set when an owner is dropped while tables it published may
    /// still be visible to the unit (no verified shutdown). A
    /// poisoned unit can never be claimed again, so nothing can
    /// re-publish or re-enable it on top of possibly-live tables.
    poisoned: [AtomicBool; MAX_DETECTED_IOMMU_UNITS],
    /// Interrupt-remapping token generation per slot (VT-d only;
    /// ADR-0125). Same non-wrapping rule as `generations`, and kept
    /// across owners, so an IR token or IR evidence minted under one
    /// enable can never match a later one, even after the counter
    /// reaches its limit.
    ir_generations: [AtomicU64; MAX_DETECTED_IOMMU_UNITS],
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl UnitOwnershipTable {
    const fn new() -> Self {
        Self {
            bases: [const { AtomicU64::new(0) }; MAX_DETECTED_IOMMU_UNITS],
            generations: [const { AtomicU64::new(0) }; MAX_DETECTED_IOMMU_UNITS],
            owned: [const { AtomicBool::new(false) }; MAX_DETECTED_IOMMU_UNITS],
            epochs: [const { AtomicU64::new(0) }; MAX_DETECTED_IOMMU_UNITS],
            poisoned: [const { AtomicBool::new(false) }; MAX_DETECTED_IOMMU_UNITS],
            ir_generations: [const { AtomicU64::new(0) }; MAX_DETECTED_IOMMU_UNITS],
        }
    }

    fn slot(&self, register_base: u64) -> Result<usize, IommuError> {
        loop {
            let mut empty = None;
            for (slot, base_slot) in self.bases.iter().enumerate() {
                let base = base_slot.load(Ordering::SeqCst);
                if base == register_base {
                    return Ok(slot);
                }
                if base == 0 && empty.is_none() {
                    empty = Some(slot);
                }
            }
            let Some(slot) = empty else {
                return Err(IommuError::DeviceMismatch);
            };
            if self.bases[slot]
                .compare_exchange(0, register_base, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return Ok(slot);
            }
            // Lost a claim race: re-scan (the winner may hold this base).
        }
    }

    /// Claim exclusive ownership of the unit at `register_base`:
    /// returns its slot and freshly minted owner epoch. Refuses a
    /// zero base, a full table (`DeviceMismatch`), a held unit
    /// (`UnitBusy`, without waiting), a poisoned unit
    /// (`UnitOwnershipPoisoned`) and an exhausted epoch. A claim
    /// advances the publication generation, so no token minted
    /// before it is valid under the new owner.
    fn claim(&self, register_base: u64) -> Result<(usize, u64), IommuError> {
        if register_base == 0 {
            return Err(IommuError::InvalidRegisterBase);
        }
        let slot = self.slot(register_base)?;
        if self.poisoned[slot].load(Ordering::SeqCst) {
            return Err(IommuError::UnitOwnershipPoisoned);
        }
        if self.owned[slot]
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(IommuError::UnitBusy);
        }
        // A dropping owner poisons before it releases ownership, so a
        // claim that won the flag re-checks poison here.
        if self.poisoned[slot].load(Ordering::SeqCst) {
            self.owned[slot].store(false, Ordering::SeqCst);
            return Err(IommuError::UnitOwnershipPoisoned);
        }
        let epoch = match mint_ownership_counter(&self.epochs[slot]) {
            Ok(epoch) => epoch,
            Err(error) => {
                self.owned[slot].store(false, Ordering::SeqCst);
                return Err(error);
            }
        };
        advance_ownership_counter(&self.generations[slot]);
        Ok((slot, epoch))
    }

    /// Owner hand-off: revoke every outstanding token, poison when
    /// published tables may still be live, then release ownership
    /// (in that order, so a racing claim sees the poison).
    fn release(&self, slot: usize, poison: bool) {
        advance_ownership_counter(&self.generations[slot]);
        advance_ownership_counter(&self.ir_generations[slot]);
        if poison {
            self.poisoned[slot].store(true, Ordering::SeqCst);
        }
        self.owned[slot].store(false, Ordering::SeqCst);
    }

    /// The global record still names this owner.
    fn owner_is_live(&self, slot: usize, register_base: u64, epoch: u64) -> bool {
        slot < MAX_DETECTED_IOMMU_UNITS
            && self.bases[slot].load(Ordering::SeqCst) == register_base
            && self.owned[slot].load(Ordering::SeqCst)
            && self.epochs[slot].load(Ordering::SeqCst) == epoch
            && !self.poisoned[slot].load(Ordering::SeqCst)
    }

    fn generation(&self, slot: usize) -> u64 {
        self.generations[slot].load(Ordering::SeqCst)
    }

    fn mint_generation(&self, slot: usize) -> Result<u64, IommuError> {
        mint_ownership_counter(&self.generations[slot])
    }

    fn advance_generation(&self, slot: usize) {
        advance_ownership_counter(&self.generations[slot]);
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn ir_generation(&self, slot: usize) -> u64 {
        self.ir_generations[slot].load(Ordering::SeqCst)
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn mint_ir_generation(&self, slot: usize) -> Result<u64, IommuError> {
        mint_ownership_counter(&self.ir_generations[slot])
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    fn advance_ir_generation(&self, slot: usize) {
        advance_ownership_counter(&self.ir_generations[slot]);
    }

    /// An interrupt-remapping binding recorded at evidence time is
    /// still in force: same live owner, IR generation unchanged.
    #[cfg(test)]
    fn ir_binding_current(&self, binding: &UnitBinding) -> bool {
        binding.slot < MAX_DETECTED_IOMMU_UNITS
            && self.owned[binding.slot].load(Ordering::SeqCst)
            && !self.poisoned[binding.slot].load(Ordering::SeqCst)
            && self.epochs[binding.slot].load(Ordering::SeqCst) == binding.epoch
            && self.ir_generations[binding.slot].load(Ordering::SeqCst) == binding.generation
    }

    /// A binding recorded at enable time is still in force.
    #[cfg(test)]
    fn binding_current(&self, binding: &UnitBinding) -> bool {
        binding.slot < MAX_DETECTED_IOMMU_UNITS
            && self.owned[binding.slot].load(Ordering::SeqCst)
            && !self.poisoned[binding.slot].load(Ordering::SeqCst)
            && self.epochs[binding.slot].load(Ordering::SeqCst) == binding.epoch
            && self.generations[binding.slot].load(Ordering::SeqCst) == binding.generation
    }

    #[cfg(test)]
    fn reset(&self) {
        for slot in 0..MAX_DETECTED_IOMMU_UNITS {
            self.bases[slot].store(0, Ordering::SeqCst);
            self.generations[slot].store(0, Ordering::SeqCst);
            self.owned[slot].store(false, Ordering::SeqCst);
            self.epochs[slot].store(0, Ordering::SeqCst);
            self.poisoned[slot].store(false, Ordering::SeqCst);
            self.ir_generations[slot].store(0, Ordering::SeqCst);
        }
    }
}

#[cfg(any(test, amdvi_unit))]
static AMDVI_OWNERSHIP: UnitOwnershipTable = UnitOwnershipTable::new();
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
static VTD_OWNERSHIP: UnitOwnershipTable = UnitOwnershipTable::new();

/// Highest generation or owner epoch that may be minted.
/// `u64::MAX` is reserved as the terminal value: once a counter
/// reaches it, no token for that unit can ever be valid again.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
const OWNERSHIP_COUNTER_LIMIT: u64 = u64::MAX - 1;

/// Mint the next value of a monotonic counter without wrapping.
/// Refuses once the counter has reached [`OWNERSHIP_COUNTER_LIMIT`]
/// and, in the same step, drives it to the terminal `u64::MAX`,
/// so a refused mint still supersedes every earlier value (a
/// token at the limit dies too). The counter therefore never
/// returns to a value it has left: a token can match only while
/// the counter still holds exactly the value it was minted at.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
fn mint_ownership_counter(counter: &AtomicU64) -> Result<u64, IommuError> {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        if current >= OWNERSHIP_COUNTER_LIMIT {
            counter.fetch_max(u64::MAX, Ordering::SeqCst);
            return Err(IommuError::PublicationGenerationExhausted);
        }
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return Ok(current + 1),
            Err(observed) => current = observed,
        }
    }
}

/// Advance a monotonic counter by one, saturating at the terminal
/// `u64::MAX` (never wrapping back to a previously minted value).
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
fn advance_ownership_counter(counter: &AtomicU64) {
    let mut current = counter.load(Ordering::SeqCst);
    while current != u64::MAX {
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return,
            Err(observed) => current = observed,
        }
    }
}

/// Exclusive ownership of one AMD-Vi unit's publication state.
///
/// Every operation that publishes bases, revokes tokens, enables
/// translation through a sealed token, or verifies shutdown takes
/// `&mut AmdViUnitOwner`. The owner is neither `Clone` nor `Copy`
/// and at most one exists per unit at a time ([`claim_amdvi_unit`]
/// refuses a second claim with `UnitBusy`), so those operations
/// are serialized for the unit by the borrow checker plus one
/// runtime claim — on any number of CPUs — instead of by an
/// unenforced single-threaded boot-path assumption. Tokens record
/// the owner epoch they were minted under and are dead for any
/// other owner, including a later owner of the same unit.
///
/// Dropping the owner revokes every outstanding token. If the
/// owner published bases and no shutdown was verified
/// ([`verify_amdvi_unit_shutdown`]), the drop also poisons the
/// unit: frames that may still be visible to the hardware stay
/// retained by the caller, and the unit can never be claimed (and
/// so never re-published or re-enabled) again.
#[derive(Debug)]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViUnitOwner {
    slot: usize,
    register_base: u64,
    segment: u16,
    epoch: u64,
    bases_may_be_live: bool,
}

#[cfg(any(test, amdvi_unit))]
impl AmdViUnitOwner {
    /// Register base of the owned unit.
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    /// True once this owner attempted a publication (successful or
    /// not) and no verified shutdown has since been recorded.
    #[cfg(test)]
    pub const fn bases_may_be_live(&self) -> bool {
        self.bases_may_be_live
    }
}

#[cfg(any(test, amdvi_unit))]
impl Drop for AmdViUnitOwner {
    fn drop(&mut self) {
        AMDVI_OWNERSHIP.release(self.slot, self.bases_may_be_live);
    }
}

/// Claim exclusive ownership of `unit`. Refuses a zero register
/// base, a full slot table (`DeviceMismatch`), a unit another
/// owner currently holds (`UnitBusy`, without waiting — safe from
/// any context, including one that interrupted the holder), a
/// poisoned unit (`UnitOwnershipPoisoned`), and an exhausted
/// owner epoch. A successful claim advances the unit's
/// publication generation, so no token minted before the claim
/// is ever valid under the new owner. Performs no register
/// access.
#[cfg(any(test, amdvi_unit))]
pub fn claim_amdvi_unit(unit: DeclaredUnit) -> Result<AmdViUnitOwner, IommuError> {
    let (slot, epoch) = AMDVI_OWNERSHIP.claim(unit.register_base)?;
    Ok(AmdViUnitOwner {
        slot,
        register_base: unit.register_base,
        segment: unit.segment,
        epoch,
        bases_may_be_live: false,
    })
}

/// The owner must name this exact declared unit and accessor.
/// Zero register accesses.
#[cfg(any(test, amdvi_unit))]
fn amdvi_owner_binds<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    regs: &R,
    unit: DeclaredUnit,
) -> Result<(), IommuError> {
    if owner.register_base != unit.register_base
        || owner.segment != unit.segment
        || regs.register_base() != unit.register_base
    {
        return Err(IommuError::DeviceMismatch);
    }
    amdvi_owner_is_live(owner)
}

/// Defensive check that the global ownership record still names
/// this owner (it always does while the owner exists; a mismatch
/// means the state was corrupted and refuses fail-closed).
#[cfg(any(test, amdvi_unit))]
fn amdvi_owner_is_live(owner: &AmdViUnitOwner) -> Result<(), IommuError> {
    if !AMDVI_OWNERSHIP.owner_is_live(owner.slot, owner.register_base, owner.epoch) {
        return Err(IommuError::UnitBusy);
    }
    Ok(())
}

/// The token must have been minted for this owner's unit, under
/// this owner's epoch, at the unit's current generation.
#[cfg(any(test, amdvi_unit))]
fn amdvi_token_binds(
    owner: &AmdViUnitOwner,
    token: &AmdViBasesVerified,
) -> Result<(), IommuError> {
    if token.register_base != owner.register_base || token.segment != owner.segment {
        return Err(IommuError::DeviceMismatch);
    }
    if token.owner_epoch != owner.epoch
        || AMDVI_OWNERSHIP.generation(owner.slot) != token.generation
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    Ok(())
}

/// Invalidate every outstanding [`AmdViBasesVerified`] token for
/// the owned unit by advancing its publication generation
/// (saturating; never wraps): gated enables refuse from this
/// point until a fresh publish by this owner mints a new token.
/// Requires the owner, so a revoke can never interleave with an
/// in-flight publish or gated enable for the same unit: when this
/// returns, no enable using an earlier token is running or can
/// start. Idempotent. Performs no register access.
#[cfg(any(test, amdvi_unit))]
pub fn revoke_amdvi_bases_verified(owner: &mut AmdViUnitOwner) {
    AMDVI_OWNERSHIP.advance_generation(owner.slot);
}

/// Sealed proof that this OS published the AMD-Vi
/// device-table/command-buffer/event-log bases for one exact
/// unit (`register_base` + `segment`), under one exclusive owner
/// epoch, at one publication generation, with every base register
/// reading back equal to the encoded word. Fields are private and
/// the only constructor is [`publish_and_verify_amdvi_bases`], so
/// the proof cannot be asserted by a caller-supplied flag, reused
/// across units or owners, or replayed after supersession,
/// revocation or an ownership hand-off (gated enables check all
/// of these plus live base readbacks, refusing with zero CONTROL
/// writes on any mismatch). A token alone is not a proof of
/// hardware isolation: it attests base publication only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViBasesVerified {
    register_base: u64,
    segment: u16,
    owner_epoch: u64,
    generation: u64,
    device_table_base: u64,
    command_buffer_base: u64,
    event_log_base: u64,
}

/// Publish the three AMD-Vi base registers for `unit` and read
/// each back; mints [`AmdViBasesVerified`] only when every write
/// succeeded, every readback equals the encoded word, and the
/// unit is still quiescent afterwards. Requires the unit's
/// [`AmdViUnitOwner`], which must name `unit` and the accessor
/// (refused before any register access otherwise).
///
/// Publication is refused on a unit that is already translating
/// (`UnitAlreadyEnabled`) or whose command/event engines are
/// running or rings are non-empty (quiescence read back from a
/// fresh snapshot), so bases are never re-pointed under an active
/// unit. The generation is minted after that check and before
/// any base write: from that point every earlier token is dead
/// whatever happens next, and the owner records that frames may
/// be live (so dropping it without a verified shutdown poisons
/// the unit). On failure the bases may be partially written; no
/// token exists, so nothing can enable against them. An exhausted
/// generation refuses with `PublicationGenerationExhausted`
/// before any base write and leaves the unit permanently
/// unpublishable.
#[cfg(any(test, amdvi_unit))]
pub fn publish_and_verify_amdvi_bases<R: IommuUnitRegisters>(
    owner: &mut AmdViUnitOwner,
    regs: &mut R,
    unit: DeclaredUnit,
    device_table_base: u64,
    command_buffer_base: u64,
    event_log_base: u64,
) -> Result<AmdViBasesVerified, IommuError> {
    amdvi_owner_binds(owner, regs, unit)?;
    check_unit_identity(regs, unit)?;
    amdvi_require_publish_quiescent(regs, unit)?;
    let generation = AMDVI_OWNERSHIP.mint_generation(owner.slot)?;
    owner.bases_may_be_live = true;
    let verified = regs
        .write64(AMDVI_REG_DEVICE_TABLE_BASE, device_table_base)
        .is_ok()
        && regs
            .write64(AMDVI_REG_COMMAND_BUFFER_BASE, command_buffer_base)
            .is_ok()
        && regs
            .write64(AMDVI_REG_EVENT_LOG_BASE, event_log_base)
            .is_ok()
        && regs.read64(AMDVI_REG_DEVICE_TABLE_BASE) == Ok(device_table_base)
        && regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE) == Ok(command_buffer_base)
        && regs.read64(AMDVI_REG_EVENT_LOG_BASE) == Ok(event_log_base);
    if !verified {
        return Err(IommuError::BasesVerificationFailed);
    }
    amdvi_require_publish_quiescent(regs, unit)?;
    Ok(AmdViBasesVerified {
        register_base: unit.register_base,
        segment: unit.segment,
        owner_epoch: owner.epoch,
        generation,
        device_table_base,
        command_buffer_base,
        event_log_base,
    })
}

/// Enable one AMD-Vi unit gated on its exclusive owner and a
/// sealed base-verification token. Argument validation runs
/// first (zero accesses on an invalid budget or bits); the owner
/// and token must then bind this exact unit and accessor, the
/// token must carry the owner's epoch and the unit's current
/// generation, and the three base registers are re-read — any
/// mismatch refuses (zero CONTROL writes). The gated core then
/// re-verifies all of it immediately before the CONTROL write.
/// Because the owner is borrowed exclusively for the whole call,
/// no publish or revoke for the unit can run between those checks
/// and the write.
#[cfg(any(test, amdvi_unit))]
pub fn enable_amdvi_unit_os_after_bases_verified<R: IommuUnitRegisters>(
    owner: &mut AmdViUnitOwner,
    regs: &mut R,
    unit: DeclaredUnit,
    extra_control_bits: u64,
    max_polls: usize,
    bases: AmdViBasesVerified,
) -> Result<AmdViUnitState, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if extra_control_bits & !AMDVI_EXTRA_CONTROL_BITS_MASK != 0 {
        return Err(IommuError::InvalidControlBits);
    }
    amdvi_owner_binds(owner, regs, unit)?;
    amdvi_token_binds(owner, &bases)?;
    if regs.read64(AMDVI_REG_DEVICE_TABLE_BASE) != Ok(bases.device_table_base)
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE) != Ok(bases.command_buffer_base)
        || regs.read64(AMDVI_REG_EVENT_LOG_BASE) != Ok(bases.event_log_base)
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    enable_amdvi_unit_os_gated(
        regs,
        unit,
        extra_control_bits,
        max_polls,
        Some((owner, &bases)),
    )
}

/// Register values a verified AMD-Vi shutdown must read back.
/// `control` must have IommuEn and every enable-class bit clear.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViShutdownTarget {
    pub control: u64,
    pub device_table_base: u64,
    pub command_buffer_base: u64,
    pub event_log_base: u64,
}

/// Sealed proof that the owned unit was read back fully stopped
/// with its original registers restored, after which no frame the
/// owner published can be reached by the unit. The only
/// constructor is [`verify_amdvi_unit_shutdown`]; callers release
/// pinned table/ring frames only on this proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViShutdownVerified {
    register_base: u64,
    segment: u16,
    owner_epoch: u64,
}

#[cfg(any(test, amdvi_unit))]
impl AmdViShutdownVerified {
    /// Register base of the unit whose shutdown was verified.
    pub const fn register_base(self) -> u64 {
        self.register_base
    }
}

/// Verify, by readback only (no register writes), that the owned
/// unit is stopped: CONTROL equals `target.control` (which must
/// have IommuEn and every enable-class bit clear — otherwise
/// `InvalidControlBits` before any access) and neither engine is
/// running, on two consecutive reads within `max_polls`
/// (`ShutdownNotVerified` otherwise); then the three bases equal
/// `target` and all four ring head/tail registers read zero. On
/// success every outstanding bases token is revoked, the owner
/// stops recording live frames (so its drop no longer poisons the
/// unit), and the sealed proof is returned. On failure nothing is
/// changed: frames must stay pinned.
#[cfg(any(test, amdvi_unit))]
pub fn verify_amdvi_unit_shutdown<R: IommuUnitRegisters>(
    owner: &mut AmdViUnitOwner,
    regs: &mut R,
    unit: DeclaredUnit,
    target: AmdViShutdownTarget,
    max_polls: usize,
) -> Result<AmdViShutdownVerified, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if target.control & (AMDVI_CONTROL_IOMMU_ENABLE | AMDVI_EXTRA_CONTROL_BITS_MASK) != 0 {
        return Err(IommuError::InvalidControlBits);
    }
    amdvi_owner_binds(owner, regs, unit)?;
    check_unit_identity(regs, unit)?;
    let running = AMDVI_STATUS_COMMAND_BUFFER_RUNNING | AMDVI_STATUS_EVENT_LOG_RUNNING;
    let mut consecutive = 0;
    for _ in 0..max_polls {
        let control = regs.read64(AMDVI_REG_CONTROL)?;
        let status = regs.read64(AMDVI_REG_STATUS)?;
        if control == target.control && status & running == 0 {
            consecutive += 1;
            if consecutive == 2 {
                break;
            }
        } else {
            consecutive = 0;
        }
    }
    if consecutive < 2 {
        return Err(IommuError::ShutdownNotVerified);
    }
    if regs.read64(AMDVI_REG_DEVICE_TABLE_BASE)? != target.device_table_base
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE)? != target.command_buffer_base
        || regs.read64(AMDVI_REG_EVENT_LOG_BASE)? != target.event_log_base
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_HEAD)? != 0
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_TAIL)? != 0
        || regs.read64(AMDVI_REG_EVENT_LOG_HEAD)? != 0
        || regs.read64(AMDVI_REG_EVENT_LOG_TAIL)? != 0
    {
        return Err(IommuError::ShutdownNotVerified);
    }
    revoke_amdvi_bases_verified(owner);
    owner.bases_may_be_live = false;
    Ok(AmdViShutdownVerified {
        register_base: owner.register_base,
        segment: owner.segment,
        owner_epoch: owner.epoch,
    })
}

/// VT-d Global Command SRTP: one-shot request to latch RTADDR as
/// the root-table pointer; GSTS RTPS is the readback. (Same
/// encoding the VT-d QEMU smoke has used since ADR-0116.)
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub const VTD_GCMD_SET_ROOT_TABLE: u32 = 1 << 30;
/// VT-d Context Command ICC: set to start a context-cache
/// invalidation; hardware clears it on completion.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub const VTD_CCMD_INVALIDATE: u64 = 1 << 63;
/// VT-d Context Command CIRG = global invalidation request.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub const VTD_CCMD_GLOBAL: u64 = 1 << 61;
/// VT-d Context Command CAIG field (bits 60:59): the granularity the
/// unit actually invalidated at. Global is 01b. Cross-checked against
/// QEMU 8.2.2 `intel_iommu_internal.h` (VTD_CCMD_CAIG_MASK,
/// VTD_CCMD_GLOBAL_INVL_A) and FreeBSD 14.1 `intel_reg.h`
/// (DMAR_CCMD_CAIG, DMAR_CCMD_CAIG_GLOB), both in the project
/// reference set (ADR-0156).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_CCMD_ACTUAL_MASK: u64 = 0b11 << 59;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_CCMD_ACTUAL_GLOBAL: u64 = 0b01 << 59;
/// Device-selective CIRG (11b at 62:61) with the source id at 31:16,
/// the function mask at 33:32 (left 0) and the domain id at 15:0, and
/// the domain (10b) and device (11b) CAIG values. Cross-checked
/// against QEMU 8.2.2 `intel_iommu_internal.h` (VTD_CCMD_DEVICE_INVL,
/// VTD_CCMD_SID, VTD_CCMD_FM, VTD_CCMD_DID, VTD_CCMD_*_INVL_A), Linux
/// v6.12 `intel-iommu.h` (DMA_CCMD_DEVICE_INVL, DMA_CCMD_SID,
/// DMA_CCMD_FM, DMA_CCMD_DID) and FreeBSD 14.1 `intel_reg.h`
/// (DMAR_CCMD_CIRG_DEV, DMAR_CCMD_SID, DMAR_CCMD_DID, DMAR_CCMD_CAIG_*),
/// all in the project reference set (ADR-0173).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_CCMD_DEVICE: u64 = 0b11 << 61;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_CCMD_ACTUAL_DOMAIN: u64 = 0b10 << 59;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_CCMD_ACTUAL_DEVICE: u64 = 0b11 << 59;

/// The CCMD value requesting device-selective invalidation of
/// `device`'s context entry in `domain_id`.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_ccmd_device(device: PciFunction, domain_id: u16) -> u64 {
    VTD_CCMD_INVALIDATE
        | VTD_CCMD_DEVICE
        | ((vtd_source_id(device) as u64) << 16)
        | domain_id as u64
}

/// The PCI source id (requester id) of `device`: bus 15:8, device
/// 7:3, function 2:0.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub const fn vtd_source_id(device: PciFunction) -> u16 {
    ((device.bus as u16) << 8) | (((device.device & 0x1f) as u16) << 3) | ((device.function & 0x7) as u16)
}

/// What CCMD.CAIG says the unit invalidated; `None` for 00b (no
/// invalidation performed).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_ccmd_actual(value: u64) -> Option<VtdContextCacheGranularity> {
    match value & VTD_CCMD_ACTUAL_MASK {
        VTD_CCMD_ACTUAL_DEVICE => Some(VtdContextCacheGranularity::Device),
        #[cfg(any(test, feature = "qemu-iommu-smoke"))]
        VTD_CCMD_ACTUAL_DOMAIN => Some(VtdContextCacheGranularity::Domain),
        #[cfg(any(test, feature = "qemu-iommu-smoke"))]
        VTD_CCMD_ACTUAL_GLOBAL => Some(VtdContextCacheGranularity::Global),
        _ => None,
    }
}

/// Exclusive ownership of one VT-d unit's root-table publication
/// state: the VT-d counterpart of [`AmdViUnitOwner`], kept in its
/// own ownership table so tokens of one family can never be
/// checked against the other's state.
///
/// Publishing a root table, revoking its token, enabling
/// translation through a token and verifying shutdown all take
/// `&mut VtdUnitOwner`; at most one owner exists per unit
/// ([`claim_vtd_unit`] refuses a second claim with `UnitBusy`).
/// Dropping the owner revokes every outstanding token, and if a
/// root table may still be live (published, no verified shutdown)
/// it also poisons the unit so it can never be claimed again.
#[derive(Debug)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdUnitOwner {
    slot: usize,
    register_base: u64,
    segment: u16,
    epoch: u64,
    root_may_be_live: bool,
    /// An interrupt-remapping table or invalidation queue published
    /// by this owner may still be live (ADR-0123).
    ir_may_be_live: bool,
    /// Next free invalidation-queue slot.
    queue_tail: u16,
    /// Status bits an earlier, verified shutdown left set, see
    /// [`Self::expect_latched`]; none on a unit fresh from reset.
    latched: u32,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdUnitOwner {
    /// This unit was in use since its reset and its shutdown was verified
    /// (ADR-0509): RTPS and IRTPS stay set in it, for no command clears them.
    /// They are then no reason to refuse it; every other bit still is.
    ///
    /// What is lost is that SRTP and SIRTP are seen to complete by a bit that
    /// rises. The specification has hardware clear the bit when it is given
    /// the command, and a read behind the write waits for it, so two reads
    /// that show it set still say the command is done; and both base
    /// registers are read back, and both caches invalidated, as always.
    #[cfg(any(test, protected_desktop))]
    pub const fn expect_latched(&mut self) {
        self.latched = VTD_GSTS_ROOT_TABLE_SET | crate::vtd_ir::VTD_GSTS_IRTPS;
    }

    /// Register base of the owned unit.
    #[cfg(test)]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    /// True once this owner attempted a root-table publication and
    /// no verified shutdown has since been recorded.
    pub const fn root_may_be_live(&self) -> bool {
        self.root_may_be_live
    }

    /// True once this owner started interrupt-remapping setup and no
    /// verified IR shutdown has since been recorded.
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn ir_may_be_live(&self) -> bool {
        self.ir_may_be_live
    }

    /// Current interrupt-remapping token generation of the owned
    /// unit (global per unit, never wraps; see `ir_generations`).
    fn ir_generation(&self) -> u64 {
        VTD_OWNERSHIP.ir_generation(self.slot)
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl Drop for VtdUnitOwner {
    fn drop(&mut self) {
        VTD_OWNERSHIP.release(self.slot, self.root_may_be_live || self.ir_may_be_live);
    }
}

/// Claim exclusive ownership of a VT-d `unit` (same rules as
/// [`claim_amdvi_unit`], separate table). No register access.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn claim_vtd_unit(unit: DeclaredUnit) -> Result<VtdUnitOwner, IommuError> {
    let (slot, epoch) = VTD_OWNERSHIP.claim(unit.register_base)?;
    Ok(VtdUnitOwner {
        slot,
        register_base: unit.register_base,
        segment: unit.segment,
        epoch,
        root_may_be_live: false,
        ir_may_be_live: false,
        queue_tail: 0,
        latched: 0,
    })
}

#[path = "vtd_ir_runtime.rs"]
mod vtd_ir_runtime;
// The kernel smokes reach the runtime through these re-exports; the host
// checks use the module itself.
#[cfg(all(not(test), any(feature = "qemu-iommu-smoke", vtd_driver_proof)))]
pub use vtd_ir_runtime::{VtdIrEnabled, VtdIrFrames, VtdIrPlatform, disable_vtd_interrupt_remapping, enable_vtd_interrupt_remapping, detach_vtd_domain_queued, disable_vtd_translation_under_ir, enable_vtd_translation_under_ir, flush_vtd_domain_iotlb_queued};
#[cfg(feature = "qemu-iommu-smoke")]
pub use vtd_ir_runtime::recheck_vtd_ir_enabled;
#[cfg(all(not(test), any(feature = "qemu-iommu-smoke", protected_desktop)))]
pub use vtd_ir_runtime::{VtdIrteInstalled, install_vtd_irte, remove_vtd_irte};
#[cfg(all(not(test), any(feature = "qemu-iommu-smoke", protected_desktop)))]
pub use vtd_ir_runtime::attach_vtd_domain_queued;
#[cfg(all(not(test), any(feature = "qemu-iommu-smoke", vtd_driver_proof)))]
pub use vtd_ir_runtime::VTD_IR_TABLE_ENTRIES;
#[cfg(test)]
pub use vtd_ir_runtime::OsRemappedInterrupts;

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_owner_binds<R: IommuUnitRegisters>(
    owner: &VtdUnitOwner,
    regs: &R,
    unit: DeclaredUnit,
) -> Result<(), IommuError> {
    if owner.register_base != unit.register_base
        || owner.segment != unit.segment
        || regs.register_base() != unit.register_base
    {
        return Err(IommuError::DeviceMismatch);
    }
    vtd_owner_is_live(owner)
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_owner_is_live(owner: &VtdUnitOwner) -> Result<(), IommuError> {
    if !VTD_OWNERSHIP.owner_is_live(owner.slot, owner.register_base, owner.epoch) {
        return Err(IommuError::UnitBusy);
    }
    Ok(())
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_token_binds(owner: &VtdUnitOwner, token: &VtdRootTableVerified) -> Result<(), IommuError> {
    if token.register_base != owner.register_base || token.segment != owner.segment {
        return Err(IommuError::DeviceMismatch);
    }
    if token.owner_epoch != owner.epoch || VTD_OWNERSHIP.generation(owner.slot) != token.generation
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    Ok(())
}

/// Invalidate every outstanding [`VtdRootTableVerified`] for the
/// owned unit (saturating generation advance). Idempotent; no
/// register access.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn revoke_vtd_root_table_verified(owner: &mut VtdUnitOwner) {
    VTD_OWNERSHIP.advance_generation(owner.slot);
}

/// VT-d Global Status QIES: queued invalidation is enabled. While it
/// is set, register-based invalidation must not be used, so the
/// register-based domain flush below refuses the unit.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
pub const VTD_GSTS_QUEUED_INVALIDATION: u32 = 1 << 26;
/// VT-d Capability ND (bits 2:0): the unit supports
/// `2^(4 + 2*ND)` domain ids; 7 is reserved.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const VTD_CAP_ND_MASK: u64 = 0b111;
/// VT-d Extended Capability IRO (bits 17:8): offset of the IOTLB
/// register set in 16-byte units. IVA is the first quadword, the
/// IOTLB invalidate register the second.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_ECAP_IRO_SHIFT: u32 = 8;
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_ECAP_IRO_MASK: u64 = 0x3ff;
/// Smallest IOTLB-register offset accepted: an IRO that would place
/// the IOTLB register over the architected VERSION..FSTS block is a
/// corrupt capability, not a register.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_MIN_OFFSET: u64 = 0x48;
/// IOTLB register IVT (bit 63): set to start an invalidation,
/// hardware clears it on completion.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_INVALIDATE: u64 = 1 << 63;
/// IOTLB register IIRG (bits 61:60) = 10b, domain-selective.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_DOMAIN_REQUEST: u64 = 2 << 60;
/// IOTLB register IAIG (bits 58:57): actual granularity reported by
/// hardware on completion. 00b means the request was not performed.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_ACTUAL_MASK: u64 = 3 << 57;
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_ACTUAL_GLOBAL: u64 = 1 << 57;
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_ACTUAL_DOMAIN: u64 = 2 << 57;
/// IOTLB register DID (bits 47:32).
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_DID_SHIFT: u32 = 32;
/// Capability DWD (bit 54) and DRD (bit 55): the unit can drain pending
/// DMA writes / reads as part of an IOTLB invalidation. Bit positions
/// agree in QEMU 8.2.2 `intel_iommu_internal.h` (VTD_CAP_DRAIN_WRITE /
/// _READ), Linux v6.12 `drivers/iommu/intel/iommu.h` (cap_write_drain /
/// cap_read_drain) and FreeBSD 14.1 `sys/x86/iommu/intel_reg.h`
/// (DMAR_CAP_DWD / DRD).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const VTD_CAP_DRAIN_WRITE: u64 = 1 << 54;
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
const VTD_CAP_DRAIN_READ: u64 = 1 << 55;
/// IOTLB register DW (bit 48) and DR (bit 49): drain pending DMA writes
/// / reads before reporting the invalidation complete. Linux v6.12
/// (DMA_TLB_WRITE_DRAIN / READ_DRAIN) and FreeBSD 14.1 (DMAR_IOTLB_DW /
/// DR) agree. Set only when the matching capability bit is set (ADR-0155).
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_DRAIN_WRITE: u64 = 1 << 48;
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
const VTD_IOTLB_DRAIN_READ: u64 = 1 << 49;

/// Which pending DMA the unit drained as part of an IOTLB invalidation
/// (ADR-0155). Each is true only when the unit advertises the drain and
/// the producer requested it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdDmaDrain {
    pub reads: bool,
    pub writes: bool,
}

/// Granularity at which hardware reported performing a
/// domain-selective IOTLB invalidation. Global is a valid
/// escalation: it covers the requested domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub enum VtdIotlbGranularity {
    Domain,
    #[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
    Global,
}

/// The granularity a detach's context-cache invalidation covered
/// (ADR-0173): device-selective as requested, or a coarser domain or
/// global invalidation the unit reported instead. Each covers the
/// detached device's entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub enum VtdContextCacheGranularity {
    Device,
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    Domain,
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    Global,
}

/// Sealed proof that this OS issued a register-based
/// domain-selective IOTLB invalidation for one exact pending DMA
/// invalidation request, on the VT-d unit it owns, while that
/// unit was translating with the root table the owner verified,
/// and observed hardware clear IVT and report domain (or global)
/// actual granularity.
///
/// It is minted after the request exists, so it cannot be a flush
/// left over from an earlier attempt, and it is neither `Clone`
/// nor `Copy`: one flush completes one request.
/// [`crate::dma_protection::DmaDomain::record_invalidation_complete`]
/// takes it by value. Fields are private; the only production
/// constructor is [`flush_vtd_domain_iotlb`].
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdDomainIotlbFlushed {
    request: InvalidationRequest,
    register_base: u64,
    owner_epoch: u64,
    root_generation: u64,
    granularity: VtdIotlbGranularity,
    drain: VtdDmaDrain,
    queued: bool,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdDomainIotlbFlushed {
    pub const fn request(&self) -> InvalidationRequest {
        self.request
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    pub const fn granularity(&self) -> VtdIotlbGranularity {
        self.granularity
    }

    /// Pending DMA the unit drained before completing (ADR-0155).
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn drain(&self) -> VtdDmaDrain {
        self.drain
    }

    /// True when the flush went through the invalidation queue
    /// (ADR-0164) rather than the IOTLB register.
    pub const fn queued(&self) -> bool {
        self.queued
    }

    /// Host-test fixture for the DMA policy state machine, which is
    /// tested without a register model. Not compiled into the kernel.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(request: InvalidationRequest, register_base: u64) -> Self {
        Self {
            request,
            register_base,
            owner_epoch: 0,
            root_generation: 0,
            granularity: VtdIotlbGranularity::Domain,
            drain: VtdDmaDrain { reads: false, writes: false },
            queued: false,
        }
    }
}

/// GSTS must show the unit translating with a root table and
/// register-based invalidation available: TES and RTPS set, QIES
/// clear.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
fn vtd_require_register_invalidation(gsts: u32) -> Result<(), IommuError> {
    if gsts == u32::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    let translating = VTD_GSTS_TRANSLATION_ENABLED | VTD_GSTS_ROOT_TABLE_SET;
    if gsts & translating != translating || gsts & VTD_GSTS_QUEUED_INVALIDATION != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(())
}

/// Issue a register-based domain-selective IOTLB invalidation for
/// `request`'s domain on the owned VT-d unit and return sealed
/// evidence that it completed.
///
/// Refuses, without writing anything, a zero poll budget, an owner
/// that is no longer live, an accessor for another unit, a stale
/// or foreign root-table token, a unit that is not translating with
/// that token's root table, a unit with queued invalidation enabled,
/// a domain id beyond CAP.ND, a corrupt ECAP.IRO and an IOTLB
/// register that already shows an invalidation in flight. After the
/// write it refuses a poll timeout and an actual granularity other
/// than domain or global. On any refusal after the write the caller
/// must record the invalidation as failed.
///
/// Encodings: IOTLB register at ECAP.IRO*16 + 8, IVT bit 63, IIRG
/// 61:60, IAIG 58:57, DID 47:32 (cross-checked against QEMU 8.2.2
/// `intel_iommu_internal.h`, kept in the project reference set).
/// Draining (DR/DW) is not requested; see ADR-0140.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
pub fn flush_vtd_domain_iotlb<R: IommuUnitRegisters>(
    owner: &VtdUnitOwner,
    root: &VtdRootTableVerified,
    regs: &mut R,
    root_table: &VtdRootTable<'_>,
    context: &VtdContextTable<'_>,
    tables: DmaTablesApplied,
    max_polls: usize,
) -> Result<VtdDomainIotlbFlushed, IommuError> {
    let request = vtd_flush_preflight(owner, root, regs.register_base(), root_table, context, tables, max_polls)?;
    vtd_require_register_invalidation(regs.read32(VTD_REG_GSTS)?)?;
    if regs.read64(VTD_REG_RTADDR)? != root.root_table_address {
        return Err(IommuError::BasesVerificationFailed);
    }
    let domain_id = request.domain_id();
    let (cap, offset) = vtd_iotlb_ready(regs, domain_id)?;
    let (granularity, drain) = vtd_domain_iotlb_issue(regs, cap, offset, domain_id, max_polls)?;
    Ok(VtdDomainIotlbFlushed {
        request,
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        root_generation: root.generation,
        granularity,
        drain,
        queued: false,
    })
}

/// Checks every VT-d domain IOTLB producer (register or queued) makes
/// before any register access, and returns the request to flush: a
/// non-zero poll budget, a request applied to VT-d tables (ADR-0153), a
/// live owner, an accessor and request naming the owned unit
/// (ADR-0141), a root token bound to the owner, and a root and context
/// table that route the request's device and domain to the applied
/// tables (ADR-0154).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_flush_preflight(
    owner: &VtdUnitOwner,
    root: &VtdRootTableVerified,
    accessor_base: u64,
    root_table: &VtdRootTable<'_>,
    context: &VtdContextTable<'_>,
    tables: DmaTablesApplied,
    max_polls: usize,
) -> Result<InvalidationRequest, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    // ADR-0153: only a request already applied to VT-d tables may be
    // flushed, so the flush cannot run ahead of the table change.
    if tables.format() != DmaTableFormat::VtdSecondLevel {
        return Err(IommuError::ForeignTable);
    }
    let request = tables.request();
    vtd_owner_is_live(owner)?;
    // ADR-0141: the accessor and the request's domain must both name
    // the owned unit; a flush on another unit proves nothing for it.
    if accessor_base != owner.register_base || request.unit_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    vtd_token_binds(owner, root)?;
    // ADR-0154: the root table must be the verified one, its entry for the
    // request's bus must name this context table, and the context entry
    // must route the request's domain to the tables the change was
    // applied in. Otherwise the flush would complete a request for tables
    // the unit never walks for this device.
    let device = request_function(request);
    if root_table.physical_address() != root.root_table_address
        || root_table.segment() != owner.segment
        || context.segment != owner.segment
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    if !root_table.contains_context_table(device.bus, context.physical_address())
        || !context.contains_second_level(device, request.domain_id(), tables.root_address())
    {
        return Err(IommuError::MappingMismatch);
    }
    Ok(request)
}

/// Checks every domain-selective IOTLB producer makes before its first
/// write: CAP.ND bounds the domain id, ECAP.IRO places the IOTLB
/// register past the architectural minimum, and no IOTLB invalidation
/// is already in flight. Returns CAP and the IOTLB register offset.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
fn vtd_iotlb_ready<R: IommuUnitRegisters>(
    regs: &mut R,
    domain_id: u16,
) -> Result<(u64, u64), IommuError> {
    let cap = vtd_cap_bounds_domain(regs, domain_id)?;
    let iro = (regs.read64(VTD_REG_ECAP)? >> VTD_ECAP_IRO_SHIFT) & VTD_ECAP_IRO_MASK;
    let offset = iro * 16 + 8;
    if offset < VTD_IOTLB_MIN_OFFSET {
        return Err(IommuError::DeviceMismatch);
    }
    if regs.read64(offset)? & VTD_IOTLB_INVALIDATE != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    Ok((cap, offset))
}

/// Read CAP and refuse a reserved CAP.ND or a domain id beyond the
/// number of domains it reports. Returns CAP.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_cap_bounds_domain<R: IommuUnitRegisters>(regs: &mut R, domain_id: u16) -> Result<u64, IommuError> {
    let cap = regs.read64(VTD_REG_CAP)?;
    let nd = cap & VTD_CAP_ND_MASK;
    if nd == VTD_CAP_ND_MASK {
        return Err(IommuError::DeviceMismatch);
    }
    if u32::from(domain_id) >= 1_u32 << (4 + 2 * nd) {
        return Err(IommuError::InvalidDomain);
    }
    Ok(cap)
}

/// Issue one domain-selective IOTLB invalidation (with the DR/DW drain
/// CAP allows, ADR-0155) and poll it to completion. Refuses a poll
/// timeout and an actual granularity other than domain or global.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
fn vtd_domain_iotlb_issue<R: IommuUnitRegisters>(
    regs: &mut R,
    cap: u64,
    offset: u64,
    domain_id: u16,
    max_polls: usize,
) -> Result<(VtdIotlbGranularity, VtdDmaDrain), IommuError> {
    // ADR-0155: ask the unit to drain pending DMA reads and writes it
    // can drain, so a revoke cannot complete while a request translated
    // through the old entry is still in flight inside the unit.
    let drain = VtdDmaDrain {
        reads: cap & VTD_CAP_DRAIN_READ != 0,
        writes: cap & VTD_CAP_DRAIN_WRITE != 0,
    };
    let mut command = VTD_IOTLB_INVALIDATE
        | VTD_IOTLB_DOMAIN_REQUEST
        | (u64::from(domain_id) << VTD_IOTLB_DID_SHIFT);
    if drain.reads {
        command |= VTD_IOTLB_DRAIN_READ;
    }
    if drain.writes {
        command |= VTD_IOTLB_DRAIN_WRITE;
    }
    regs.write64(offset, command)?;
    let mut completed = None;
    for _ in 0..max_polls {
        let value = regs.read64(offset)?;
        if value & VTD_IOTLB_INVALIDATE == 0 {
            completed = Some(value);
            break;
        }
        core::hint::spin_loop();
    }
    let value = completed.ok_or(IommuError::EnableTimeout)?;
    let granularity = match value & VTD_IOTLB_ACTUAL_MASK {
        VTD_IOTLB_ACTUAL_DOMAIN => VtdIotlbGranularity::Domain,
        VTD_IOTLB_ACTUAL_GLOBAL => VtdIotlbGranularity::Global,
        _ => return Err(IommuError::DeviceMismatch),
    };
    Ok((granularity, drain))
}

/// Sealed proof that this OS detached one retired domain's device on the
/// VT-d unit it owns (ADR-0156): the context entry that routed the device
/// to the retired id and tables was cleared and read back all zero, then
/// a global context-cache invalidation completed with global actual
/// granularity, then a domain-selective IOTLB invalidation for the id
/// completed, all while the unit translated with the verified root
/// table. Neither `Clone` nor `Copy`; the only production constructor is
/// [`detach_vtd_domain`], and only the allocator that leased the id
/// accepts it, for exactly the retirement it names.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdDomainDetached {
    target: DetachTarget,
    register_base: u64,
    owner_epoch: u64,
    root_generation: u64,
    granularity: VtdIotlbGranularity,
    context_cache: VtdContextCacheGranularity,
    drain: VtdDmaDrain,
    queued: bool,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdDomainDetached {
    /// The context-cache invalidation's granularity: what CCMD.CAIG
    /// reported for the register path, the descriptor submitted for
    /// the queued one (ADR-0173).
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn context_cache(&self) -> VtdContextCacheGranularity {
        self.context_cache
    }

    pub const fn target(&self) -> DetachTarget {
        self.target
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn granularity(&self) -> VtdIotlbGranularity {
        self.granularity
    }

    #[cfg(test)]
    pub const fn drain(&self) -> VtdDmaDrain {
        self.drain
    }

    /// True when both invalidations went through the invalidation
    /// queue (ADR-0165) rather than the CCMD and IOTLB registers.
    pub const fn queued(&self) -> bool {
        self.queued
    }

    /// Host-test fixture for the allocator. Not compiled into the kernel.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(target: DetachTarget, register_base: u64) -> Self {
        Self {
            target,
            register_base,
            owner_epoch: 0,
            root_generation: 0,
            granularity: VtdIotlbGranularity::Domain,
            context_cache: VtdContextCacheGranularity::Device,
            drain: VtdDmaDrain { reads: false, writes: false },
            queued: false,
        }
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
fn function_of(device: PciDevice) -> PciFunction {
    PciFunction {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    }
}

/// Detach a retired domain's device from its id on the owned VT-d unit
/// and return sealed evidence (ADR-0156).
///
/// Refuses, without writing anything: a zero poll budget; a target of
/// another IOMMU family; an owner that is no longer live; an accessor or
/// target for another unit; a stale or foreign root-table token; a root
/// table or context table other than the verified path for the device's
/// bus; a context entry that does not route the device to the target id
/// and `second_level_root`; a unit not translating with that root table
/// or with queued invalidation enabled; a domain id beyond CAP.ND; a
/// corrupt ECAP.IRO; and a context-cache or IOTLB invalidation already
/// in flight. Then it clears the context entry, invalidates the context
/// cache for the device (ADR-0173) and the IOTLB for the id. Any refusal after the entry
/// was cleared leaves the device blocked and returns no evidence, so the
/// id stays leased.
///
/// Encodings: CCMD at 0x28 with ICC bit 63, CIRG device 11b at 62:61,
/// the source id at 31:16 and the domain id at 15:0 ([`vtd_ccmd_device`],
/// ADR-0173), CAIG at 60:59; the IOTLB command is the one
/// [`flush_vtd_domain_iotlb`] uses.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub fn detach_vtd_domain<R: IommuUnitRegisters>(
    owner: &VtdUnitOwner,
    root: &VtdRootTableVerified,
    regs: &mut R,
    root_table: &VtdRootTable<'_>,
    context: &mut VtdContextTable<'_>,
    target: DetachTarget,
    second_level_root: u64,
    max_polls: usize,
) -> Result<VtdDomainDetached, IommuError> {
    let (device, domain_id) = vtd_detach_preflight(
        owner,
        root,
        regs.register_base(),
        root_table,
        context,
        target,
        second_level_root,
        max_polls,
    )?;
    vtd_require_register_invalidation(regs.read32(VTD_REG_GSTS)?)?;
    if regs.read64(VTD_REG_RTADDR)? != root.root_table_address {
        return Err(IommuError::BasesVerificationFailed);
    }
    let (cap, offset) = vtd_iotlb_ready(regs, domain_id)?;
    if regs.read64(VTD_REG_CCMD)? & VTD_CCMD_INVALIDATE != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    context.remove_second_level(device, domain_id, second_level_root)?;
    if !context.is_absent(device) {
        return Err(IommuError::CorruptTable);
    }
    fence(Ordering::SeqCst);
    // ADR-0173: only this device's cached context, not every device's.
    regs.write64(VTD_REG_CCMD, vtd_ccmd_device(device, domain_id))?;
    let mut completed = None;
    for _ in 0..max_polls {
        let value = regs.read64(VTD_REG_CCMD)?;
        if value & VTD_CCMD_INVALIDATE == 0 {
            completed = Some(value);
            break;
        }
        core::hint::spin_loop();
    }
    let value = completed.ok_or(IommuError::EnableTimeout)?;
    // CAIG 00b means nothing was invalidated; any other value covers
    // the device (the unit may widen a device-selective request).
    let context_cache = vtd_ccmd_actual(value).ok_or(IommuError::DeviceMismatch)?;
    let (granularity, drain) = vtd_domain_iotlb_issue(regs, cap, offset, domain_id, max_polls)?;
    Ok(VtdDomainDetached {
        target,
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        root_generation: root.generation,
        granularity,
        context_cache,
        drain,
        queued: false,
    })
}

/// Checks every VT-d detach producer (register or queued) makes before
/// any register access, returning the device and domain id: a non-zero
/// budget, a VT-d target, a live owner, an accessor and target naming
/// the owned unit, a root token bound to the owner, and a root and
/// context table on the verified path whose entry routes the device to
/// the target id and `second_level_root` (ADR-0156).
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_detach_preflight(
    owner: &VtdUnitOwner,
    root: &VtdRootTableVerified,
    accessor_base: u64,
    root_table: &VtdRootTable<'_>,
    context: &VtdContextTable<'_>,
    target: DetachTarget,
    second_level_root: u64,
    max_polls: usize,
) -> Result<(PciFunction, u16), IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if target.family() != IommuFamily::IntelVtd {
        return Err(IommuError::ForeignTable);
    }
    vtd_owner_is_live(owner)?;
    if accessor_base != owner.register_base || target.unit_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    vtd_token_binds(owner, root)?;
    let device = function_of(target.device());
    let domain_id = target.domain_id();
    if root_table.physical_address() != root.root_table_address
        || root_table.segment() != owner.segment
        || context.segment != owner.segment
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    if !root_table.contains_context_table(device.bus, context.physical_address())
        || !context.contains_second_level(device, domain_id, second_level_root)
    {
        return Err(IommuError::MappingMismatch);
    }
    Ok((device, domain_id))
}

/// Sealed proof that this OS published one root table for one
/// exact VT-d unit, under one owner epoch, at one publication
/// generation: RTADDR read back equal to the table address, the
/// SRTP command was observed completing (GSTS RTPS rose from clear
/// and held on two consecutive reads), and a global context-cache
/// invalidation completed. Fields are private; the only
/// constructor is [`publish_and_verify_vtd_root_table`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdRootTableVerified {
    register_base: u64,
    segment: u16,
    owner_epoch: u64,
    generation: u64,
    root_table_address: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdRootTableVerified {
    #[cfg(test)]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    #[cfg(test)]
    pub const fn root_table_address(&self) -> u64 {
        self.root_table_address
    }
}

/// GSTS must show the unit idle for root-table publication: every
/// status bit clear. Refusing any other set bit (TE, or the IR,
/// queued-invalidation or compatibility-format status bits) keeps
/// the plain one-command GCMD writes below exactly
/// state-preserving without depending on a persistent-bit mask
/// that has not yet been verified against the specification.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_require_idle(gsts: u32) -> Result<(), IommuError> {
    if gsts == u32::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    if gsts & VTD_GSTS_TRANSLATION_ENABLED != 0 {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    if gsts != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(())
}

/// GSTS must show a published root table and nothing else: RTPS
/// set, TE clear, every other status bit clear.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
fn vtd_require_root_only(gsts: u32) -> Result<(), IommuError> {
    if gsts == u32::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    if gsts & VTD_GSTS_TRANSLATION_ENABLED != 0 {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    if gsts != VTD_GSTS_ROOT_TABLE_SET {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(())
}

/// Publish `root_table_address` as `unit`'s root table and verify
/// it, minting a [`VtdRootTableVerified`].
///
/// In order: zero poll budget, a root address that is zero, not
/// 4 KiB aligned or beyond the unit's address width, and an owner
/// or accessor that is not bound to this unit all refuse before
/// any register access. Then GSTS must read fully idle (see
/// `vtd_require_idle`; in particular RTPS clear, so the SRTP
/// completion is an observed transition, not a stale bit; but see
/// [`VtdUnitOwner::expect_latched`]). A
/// generation is minted and the owner marked possibly-live before
/// the first write, so a failure after it can never leave a usable
/// token and dropping the owner poisons the unit. Writes RTADDR,
/// writes GCMD SRTP alone, bounded-polls for RTPS on two
/// consecutive reads with TE clear, checks the RTADDR readback,
/// runs a global context-cache invalidation to completion, and
/// re-checks that GSTS shows only RTPS. The table's contents are
/// the caller's (built and audited with `VtdRootTable`); the low
/// 12 RTADDR bits are written as zero (no translation-table-mode
/// selection is encoded). IOTLB invalidation for mappings stays
/// with the caller's domain invalidation flow.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn publish_and_verify_vtd_root_table<R: IommuUnitRegisters>(
    owner: &mut VtdUnitOwner,
    regs: &mut R,
    unit: DeclaredUnit,
    root_table_address: u64,
    max_polls: usize,
) -> Result<VtdRootTableVerified, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if root_table_address == 0
        || root_table_address & 0xfff != 0
        || unit.physical_address_width == 0
        || unit.physical_address_width > 64
        || (unit.physical_address_width < 64
            && root_table_address >> unit.physical_address_width != 0)
    {
        return Err(IommuError::InvalidPage);
    }
    vtd_owner_binds(owner, regs, unit)?;
    check_unit_identity(regs, unit)?;
    let gsts = regs.read32(VTD_REG_GSTS)?;
    vtd_require_idle(if gsts == u32::MAX { gsts } else { gsts & !owner.latched })?;
    let generation = VTD_OWNERSHIP.mint_generation(owner.slot)?;
    owner.root_may_be_live = true;
    regs.write64(VTD_REG_RTADDR, root_table_address)?;
    regs.write32(VTD_REG_GCMD, VTD_GCMD_SET_ROOT_TABLE)?;
    let mut stable = 0usize;
    for _ in 0..max_polls {
        let gsts = regs.read32(VTD_REG_GSTS)?;
        if gsts & VTD_GSTS_TRANSLATION_ENABLED != 0 || gsts == u32::MAX {
            return Err(IommuError::DeviceMismatch);
        }
        if gsts & VTD_GSTS_ROOT_TABLE_SET != 0 {
            stable += 1;
            if stable >= 2 {
                break;
            }
        } else {
            stable = 0;
        }
        core::hint::spin_loop();
    }
    if stable < 2 {
        return Err(IommuError::EnableTimeout);
    }
    if regs.read64(VTD_REG_RTADDR)? != root_table_address {
        return Err(IommuError::BasesVerificationFailed);
    }
    if regs.read64(VTD_REG_CCMD)? & VTD_CCMD_INVALIDATE != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    regs.write64(VTD_REG_CCMD, VTD_CCMD_INVALIDATE | VTD_CCMD_GLOBAL)?;
    let mut completed = false;
    for _ in 0..max_polls {
        if regs.read64(VTD_REG_CCMD)? & VTD_CCMD_INVALIDATE == 0 {
            completed = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !completed {
        return Err(IommuError::EnableTimeout);
    }
    let gsts = regs.read32(VTD_REG_GSTS)?;
    vtd_require_root_only(if gsts == u32::MAX { gsts } else { gsts & !(owner.latched & !VTD_GSTS_ROOT_TABLE_SET) })?;
    Ok(VtdRootTableVerified {
        register_base: unit.register_base,
        segment: unit.segment,
        owner_epoch: owner.epoch,
        generation,
        root_table_address,
    })
}

/// Live re-check of a root-table token immediately before a TE
/// write: owner still live, token minted for this owner at the
/// current generation, RTADDR still reads the token's table, and
/// GSTS shows only RTPS. Returns the fresh before-snapshot.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
fn vtd_recheck_root<R: IommuUnitRegisters>(
    owner: &VtdUnitOwner,
    token: &VtdRootTableVerified,
    regs: &mut R,
    unit: DeclaredUnit,
) -> Result<VtdUnitState, IommuError> {
    vtd_owner_is_live(owner)?;
    vtd_token_binds(owner, token)?;
    let gsts = regs.read32(VTD_REG_GSTS)?;
    vtd_require_root_only(gsts)?;
    if regs.read64(VTD_REG_RTADDR)? != token.root_table_address {
        return Err(IommuError::BasesVerificationFailed);
    }
    VtdUnitState::from_snapshot(
        unit.register_base,
        unit.physical_address_width,
        unit.segment,
        gsts,
    )
}

/// Enable translation on one VT-d unit through a sealed root-table
/// token. Zero poll budget, an unbound owner/accessor and a stale
/// or foreign token refuse with zero register accesses; the live
/// re-check (`vtd_recheck_root`) runs immediately before the single
/// GCMD TE write, and the existing two-read TE poll confirms the
/// transition. GSTS showing only RTPS means TE is the only
/// persistent command bit in play, so writing TE alone preserves
/// state exactly.
#[cfg(any(test, feature = "qemu-iommu-smoke", all(vtd_driver_proof, not(protected_desktop))))]
pub fn enable_vtd_unit_os_after_root_verified<R: IommuUnitRegisters>(
    owner: &mut VtdUnitOwner,
    regs: &mut R,
    unit: DeclaredUnit,
    max_polls: usize,
    token: VtdRootTableVerified,
) -> Result<VtdUnitState, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_binds(owner, regs, unit)?;
    vtd_token_binds(owner, &token)?;
    check_unit_identity(regs, unit)?;
    let before = vtd_recheck_root(owner, &token, regs, unit)?;
    regs.write32(VTD_REG_GCMD, VTD_GCMD_TRANSLATION_ENABLE)?;
    poll_vtd_enabled(regs, unit, before, max_polls)
}

/// Proof that this OS observed a VT-d unit with translation
/// disabled and no other status bit set except RTPS, on two
/// consecutive reads, under one owner epoch. Not proof that
/// devices are quiesced: with TE clear, VT-d passes DMA through
/// untranslated, so bus mastering must already be off before the
/// caller disables translation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdShutdownVerified {
    register_base: u64,
    segment: u16,
    owner_epoch: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl VtdShutdownVerified {
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }
}

/// Verify that the caller's translation-disable took effect, then
/// revoke the unit's root-table tokens and record that no table
/// published by this owner is live any more (frames may then be
/// released and the owner dropped without poisoning). Requires TE
/// clear and no status bit other than RTPS on two consecutive GSTS
/// reads within `max_polls`; RTPS itself cannot be cleared by a
/// command and is tolerated. IRTPS latches the same way once an
/// interrupt-remapping table was set, so it is tolerated too, but only
/// when this owner verified its interrupt remapping down (ADR-0166);
/// an owner still marked IR-live is refused before any access.
/// Writes nothing.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub fn verify_vtd_unit_shutdown<R: IommuUnitRegisters>(
    owner: &mut VtdUnitOwner,
    regs: &mut R,
    unit: DeclaredUnit,
    max_polls: usize,
) -> Result<VtdShutdownVerified, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_binds(owner, regs, unit)?;
    check_unit_identity(regs, unit)?;
    if owner.ir_may_be_live {
        return Err(IommuError::UnitAlreadyEnabled);
    }
    let latched = VTD_GSTS_ROOT_TABLE_SET | crate::vtd_ir::VTD_GSTS_IRTPS;
    let mut stable = 0usize;
    for _ in 0..max_polls {
        let gsts = regs.read32(VTD_REG_GSTS)?;
        if gsts != u32::MAX && gsts & !latched == 0 {
            stable += 1;
            if stable >= 2 {
                revoke_vtd_root_table_verified(owner);
                owner.root_may_be_live = false;
                return Ok(VtdShutdownVerified {
                    register_base: unit.register_base,
                    segment: unit.segment,
                    owner_epoch: owner.epoch,
                });
            }
        } else {
            stable = 0;
        }
        core::hint::spin_loop();
    }
    Err(IommuError::ShutdownNotVerified)
}

/// Per-unit liveness binding recorded by a gated producer: the
/// owner slot, owner epoch and publication generation that were
/// current when the unit was enabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
struct UnitBinding {
    slot: usize,
    epoch: u64,
    generation: u64,
}

#[cfg(test)]
const UNBOUND_UNIT: UnitBinding = UnitBinding {
    slot: 0,
    epoch: u64::MAX,
    generation: u64::MAX,
};

/// Sealed result of a runtime enable producer: the
/// `(os_enabled, declared)` pair counted over this call's own
/// bracketing snapshots, bound to the backend family that produced
/// it and to the segments of the declared set it covered. AMD-Vi
/// results also record, per unit, the exclusive owner epoch and
/// publication generation the enable ran under, so the result goes
/// stale as soon as any unit's tokens are revoked, its owner is
/// dropped or its shutdown is verified ([`Self::is_current`]).
/// The fields are private and construction exists only in the
/// producers below, so a value crossing module boundaries proves
/// it came from measured runtime operations over the complete
/// ACPI declared set — a literal pair cannot be fabricated outside
/// this module. Validators consume this token, never
/// caller-argued counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct OsEnabledUnits {
    enabled: u32,
    declared: u32,
    family: FirmwareIommuBackend,
    unit_count: usize,
    binding_count: usize,
    segments: [u16; MAX_DETECTED_IOMMU_UNITS],
    /// Register base of each covered unit, index-aligned with
    /// `segments`, so consumers can bind firmware group evidence
    /// to the exact unit this OS enabled (ADR-0120).
    register_bases: [u64; MAX_DETECTED_IOMMU_UNITS],
    bindings: [UnitBinding; MAX_DETECTED_IOMMU_UNITS],
    /// The translation root this OS published to each covered unit
    /// and read back before enabling it, index-aligned with
    /// `segments` (ADR-0168): VT-d RTADDR, AMD-Vi device table base
    /// register. Recorded only by the gated producers.
    translation_roots: [u64; MAX_DETECTED_IOMMU_UNITS],
    roots_recorded: bool,
    /// Host-test fixtures only: a fixed currency answer for
    /// consumers outside this module that cannot own real units.
    #[cfg(test)]
    fixture_current: Option<bool>,
}

#[cfg(test)]
impl OsEnabledUnits {
    /// Units this OS enabled and verified by readback transition.
    pub const fn enabled(self) -> u32 {
        self.enabled
    }

    /// Declared units covered by the producing call (complete set).
    pub const fn declared(self) -> u32 {
        self.declared
    }

    /// Backend family of the producer that minted this result.
    pub const fn family(self) -> FirmwareIommuBackend {
        self.family
    }

    /// True when some unit of the covered declared set belongs to
    /// `segment`. A result never vouches for a segment it did not
    /// enable a unit in.
    pub fn covers_segment(&self, segment: u16) -> bool {
        self.segments[..self.unit_count].contains(&segment)
    }

    /// Whether this result covers the unit at `register_base` in
    /// `segment` (both must match on the same entry). Firmware
    /// group evidence names its claiming unit this way; a group
    /// whose unit this OS did not enable binds to nothing.
    pub fn covers_unit(&self, segment: u16, register_base: u64) -> bool {
        self.segments[..self.unit_count]
            .iter()
            .zip(self.register_bases[..self.unit_count].iter())
            .any(|(&s, &base)| s == segment && base == register_base)
    }

    /// Whether the enable this result attests is still in force as
    /// far as the OS's own ownership state can show. AMD-Vi: every
    /// unit's owner must still be live under the same epoch and the
    /// publication generation unchanged since the enable (a revoke,
    /// re-publish, shutdown verification, owner drop or poison all
    /// make it stale). VT-d: the same rules over the VT-d ownership
    /// table and root-table generations (ADR-0119); results of the
    /// ungated host-test producer carry no bindings and are never
    /// current.
    /// Not a hardware readback: callers that need live register
    /// state must still read it.
    pub fn is_current(&self) -> bool {
        #[cfg(test)]
        if let Some(current) = self.fixture_current {
            return current;
        }
        match self.family {
            FirmwareIommuBackend::AmdVi => self.bindings_current(&AMDVI_OWNERSHIP),
            FirmwareIommuBackend::IntelVtd => self.bindings_current(&VTD_OWNERSHIP),
            FirmwareIommuBackend::Unavailable | FirmwareIommuBackend::Ambiguous => false,
        }
    }

    /// The translation root this OS published and verified for the
    /// covered unit at (`segment`, `register_base`) before enabling it
    /// (ADR-0168). `None` for an uncovered unit or a token from the
    /// ungated producer, which records no roots. Whether the
    /// publication is still in force is [`Self::is_current`].
    pub fn translation_root_of(&self, segment: u16, register_base: u64) -> Option<u64> {
        if !self.roots_recorded {
            return None;
        }
        (0..self.unit_count)
            .find(|&index| {
                self.segments[index] == segment && self.register_bases[index] == register_base
            })
            .map(|index| self.translation_roots[index])
    }

    /// Every unit of the covered declared set carries a binding, and
    /// each binding is still in force in `table`. A result with no
    /// bindings (the ungated host-test VT-d producer) is never
    /// current.
    fn bindings_current(&self, table: &UnitOwnershipTable) -> bool {
        self.binding_count != 0
            && self.binding_count == self.unit_count
            && self.bindings[..self.binding_count]
                .iter()
                .all(|binding| table.binding_current(binding))
    }

    /// Host-test fixture for consumers outside this module (the DMA
    /// validator's tests), which cannot own real units. Not compiled
    /// into any kernel build. Its currency is fixed: current unless
    /// `stale` is set. Producer-minted results never use this path.
    pub fn test_fixture(
        family: FirmwareIommuBackend,
        enabled: u32,
        declared: u32,
        units: &[(u16, u64)],
        stale: bool,
    ) -> Self {
        let mut fixture = Self {
            enabled,
            declared,
            family,
            unit_count: units.len(),
            binding_count: 0,
            segments: [0; MAX_DETECTED_IOMMU_UNITS],
            register_bases: [0; MAX_DETECTED_IOMMU_UNITS],
            bindings: [UNBOUND_UNIT; MAX_DETECTED_IOMMU_UNITS],
            translation_roots: [0; MAX_DETECTED_IOMMU_UNITS],
            roots_recorded: false,
            fixture_current: Some(!stale),
        };
        for (index, &(segment, register_base)) in units.iter().enumerate() {
            fixture.segments[index] = segment;
            fixture.register_bases[index] = register_base;
        }
        fixture
    }

    /// Host-test fixtures only: record a published root per unit, as
    /// the gated producers do.
    pub fn with_translation_roots(mut self, roots: &[u64]) -> Self {
        assert_eq!(roots.len(), self.unit_count);
        self.translation_roots[..roots.len()].copy_from_slice(roots);
        self.roots_recorded = true;
        self
    }
}

/// Materialize the complete ACPI declared set, refusing overflow
/// (firmware declared more units than the bounded list holds —
/// `declared()` reports MAX+1 while `iter()` truncates) and DMAR
/// conflicting repeats (detection not-ready). Completeness is
/// derived here from `DeclaredUnits` itself, never from a
/// caller-supplied slice: a subset cannot be passed.
#[cfg(test)]
fn materialize_declared(
    declared: &DeclaredUnits,
    storage: &mut [DeclaredUnit; MAX_DETECTED_IOMMU_UNITS],
) -> Result<usize, IommuError> {
    let mut count = 0usize;
    for unit in declared.iter() {
        storage[count] = unit;
        count += 1;
    }
    if declared.declared() != count || declared.conflicting_repeats() != 0 {
        return Err(IommuError::DeviceMismatch);
    }
    Ok(count)
}

#[cfg(test)]
fn check_declared_set<R: IommuUnitRegisters>(
    units: &[&mut R],
    declared: &[DeclaredUnit],
) -> Result<(), IommuError> {
    if declared.is_empty() || units.len() != declared.len() {
        return Err(IommuError::DeviceMismatch);
    }
    // `register_base` alone identifies the physical aperture:
    // segment is a firmware-declared claim stamped into snapshots,
    // never measured from hardware. Two declared units — or two
    // accessors — naming one aperture would snapshot and enable
    // the same physical unit twice and double-count it, so bases
    // must be unique across both lists regardless of segment.
    for (index, unit) in declared.iter().enumerate() {
        if declared[..index]
            .iter()
            .any(|o| o.register_base == unit.register_base)
        {
            return Err(IommuError::DeviceMismatch);
        }
    }
    for (index, regs) in units.iter().enumerate() {
        if units[..index]
            .iter()
            .any(|o| o.register_base() == regs.register_base())
        {
            return Err(IommuError::DeviceMismatch);
        }
    }
    Ok(())
}

/// `GateCounts` units producer for VT-d. Completeness is derived
/// from the ACPI `DeclaredUnits` itself (`materialize_declared`
/// refuses overflow and conflicting repeats): the complete
/// declared set is enabled here, and every declared unit must
/// transition disabled→enabled under this call's own writes for a
/// token to be minted. Phase one snapshots every unit
/// (identity-checked against its accessor) before any write
/// exists, so a firmware-pre-enabled or foreign unit anywhere
/// refuses the whole set with zero writes. Phase two re-snapshots
/// each unit immediately before its write (still disabled and
/// RTPS-stable versus preflight — preflight state never carries
/// stale across another unit's poll), then writes and polls.
/// Phase three takes a fresh after-snapshot of every unit, so a
/// unit that regressed after its own poll is still caught. A
/// failure in phases two/three may leave earlier units enabled in
/// hardware (no rollback sweep is attempted — a wiring decision);
/// no token is returned and a retry refuses those units as
/// already enabled — the set must be treated as failed wholesale,
/// never partially counted. Counts come from
/// [`count_vtd_os_enabled`] over phases one/three, never from
/// caller-supplied snapshots.
///
/// Precondition (wiring gate): each unit's root table must already
/// be published via RTADDR before this call; enabling against a
/// firmware-planted or stale root would still count.
/// `units[i]` must be the accessor bound to the i-th declared
/// unit in `DeclaredUnits` iteration order.
///
/// Restricted to host tests: it consumes no sealed root-table
/// proof, so a production driver loader must not be able to call
/// it (ADR-0117), and the result it returns carries no ownership
/// bindings, so it is never current ([`OsEnabledUnits::is_current`])
/// and no validator accepts it. Production code uses
/// [`enable_vtd_units_os_verified`].
#[cfg(test)]
pub fn enable_vtd_units_os<R: IommuUnitRegisters>(
    units: &mut [&mut R],
    declared: &DeclaredUnits,
    max_polls: usize,
) -> Result<OsEnabledUnits, IommuError> {
    enable_vtd_units_os_core(units, None, declared, max_polls)
}

/// The VT-d set producer gated by exclusive owners and sealed
/// root-table tokens: the [`enable_vtd_units_os`] contract plus,
/// for every declared unit `i`, `owners[i]` and `roots[i]` must be
/// bound to it and current. Missing, reordered, foreign, stale or
/// revoked tokens refuse the whole set with zero register
/// accesses; each unit's live re-check (owner, token generation,
/// RTADDR readback, GSTS showing only RTPS) runs again
/// immediately before its TE write. The result records each
/// unit's owner epoch and root generation, so it goes stale as
/// soon as any unit's token is revoked, its shutdown verified or
/// its owner dropped.
#[cfg(test)]
pub fn enable_vtd_units_os_verified<R: IommuUnitRegisters>(
    units: &mut [&mut R],
    owners: &mut [&mut VtdUnitOwner],
    roots: &[VtdRootTableVerified],
    declared: &DeclaredUnits,
    max_polls: usize,
) -> Result<OsEnabledUnits, IommuError> {
    enable_vtd_units_os_core(units, Some((&*owners, roots)), declared, max_polls)
}

#[cfg(test)]
fn enable_vtd_units_os_core<R: IommuUnitRegisters>(
    units: &mut [&mut R],
    gate: Option<(&[&mut VtdUnitOwner], &[VtdRootTableVerified])>,
    declared: &DeclaredUnits,
    max_polls: usize,
) -> Result<OsEnabledUnits, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    let mut declared_list = [DeclaredUnit {
        segment: 0,
        register_base: 0,
        physical_address_width: 48,
    }; MAX_DETECTED_IOMMU_UNITS];
    let count = materialize_declared(declared, &mut declared_list)?;
    let declared = &declared_list[..count];
    check_declared_set(units, declared)?;
    // Phase zero (gated): every owner and token bound to its unit
    // and current, before any register access.
    if let Some((owners, roots)) = gate {
        if owners.len() != count || roots.len() != count {
            return Err(IommuError::DeviceMismatch);
        }
        for index in 0..count {
            vtd_owner_binds(owners[index], &*units[index], declared[index])?;
            vtd_token_binds(owners[index], &roots[index])?;
        }
    }
    // Phase one: preflight snapshots, zero writes so far.
    let mut before = [None; MAX_DETECTED_IOMMU_UNITS];
    for (index, (regs, unit)) in units.iter_mut().zip(declared.iter()).enumerate() {
        check_unit_identity(regs, *unit)?;
        let state = match gate {
            Some((owners, roots)) => vtd_recheck_root(owners[index], &roots[index], regs, *unit)?,
            None => snapshot_vtd(regs, *unit)?,
        };
        if state.translation_enabled {
            return Err(IommuError::UnitAlreadyEnabled);
        }
        before[index] = Some(state);
    }
    // Phase two: fresh still-disabled snapshot (gated: the full
    // live root re-check) immediately before each write, then
    // write and bounded-poll.
    for (index, (regs, unit)) in units.iter_mut().zip(declared.iter()).enumerate() {
        let prior = before[index].ok_or(IommuError::DeviceMismatch)?;
        let fresh = match gate {
            Some((owners, roots)) => vtd_recheck_root(owners[index], &roots[index], regs, *unit)?,
            None => snapshot_vtd(regs, *unit)?,
        };
        if fresh.translation_enabled {
            return Err(IommuError::UnitAlreadyEnabled);
        }
        if fresh.root_table_set != prior.root_table_set {
            return Err(IommuError::DeviceMismatch);
        }
        regs.write32(VTD_REG_GCMD, VTD_GCMD_TRANSLATION_ENABLE)?;
        poll_vtd_enabled(regs, *unit, prior, max_polls)?;
    }
    // Phase three: fresh after-snapshots for the whole set.
    let mut after = [None; MAX_DETECTED_IOMMU_UNITS];
    for (index, (regs, unit)) in units.iter_mut().zip(declared.iter()).enumerate() {
        after[index] = Some(snapshot_vtd(regs, *unit)?);
    }
    let mut before_states = [VtdUnitState {
        register_base: 0,
        segment: 0,
        translation_enabled: false,
        root_table_set: false,
    }; MAX_DETECTED_IOMMU_UNITS];
    let mut after_states = before_states;
    for index in 0..count {
        before_states[index] = before[index].ok_or(IommuError::DeviceMismatch)?;
        after_states[index] = after[index].ok_or(IommuError::DeviceMismatch)?;
    }
    let (enabled, declared_count) =
        count_vtd_os_enabled(&before_states[..count], &after_states[..count])?;
    if enabled as usize != count {
        return Err(IommuError::DeviceMismatch);
    }
    let mut segments = [0; MAX_DETECTED_IOMMU_UNITS];
    let mut register_bases = [0; MAX_DETECTED_IOMMU_UNITS];
    let mut bindings = [UNBOUND_UNIT; MAX_DETECTED_IOMMU_UNITS];
    let mut translation_roots = [0; MAX_DETECTED_IOMMU_UNITS];
    let mut binding_count = 0;
    for (index, unit) in declared.iter().enumerate() {
        segments[index] = unit.segment;
        register_bases[index] = unit.register_base;
        if let Some((owners, roots)) = gate {
            bindings[index] = UnitBinding {
                slot: owners[index].slot,
                epoch: owners[index].epoch,
                generation: roots[index].generation,
            };
            translation_roots[index] = roots[index].root_table_address;
            binding_count = count;
        }
    }
    Ok(OsEnabledUnits {
        enabled,
        declared: declared_count,
        family: FirmwareIommuBackend::IntelVtd,
        unit_count: count,
        binding_count,
        segments,
        register_bases,
        bindings,
        translation_roots,
        roots_recorded: gate.is_some(),
        #[cfg(test)]
        fixture_current: None,
    })
}

/// `GateCounts` units producer for AMD-Vi: the
/// [`enable_vtd_units_os`] contract over AMD-Vi units —
/// completeness derived from `DeclaredUnits`, preflight snapshots
/// before any write, a fresh still-disabled snapshot (and fresh
/// CONTROL word — preflight words are never written back stale)
/// immediately before each unit's write, CONTROL writes preserving
/// every other live bit plus the allowlisted
/// `extra_control_bits`, bounded polls requiring every requested
/// bit read back on two consecutive reads, and a final fresh
/// sweep counted by [`count_amdvi_os_enabled`]. Any partial
/// failure returns no token and the set must be treated as failed
/// wholesale.
///
/// Every unit must be presented with its exclusive
/// [`AmdViUnitOwner`] and a sealed [`AmdViBasesVerified`] token
/// minted by that owner at the unit's current generation
/// (`owners[i]`/`bases[i]` aligned with the declared order); this
/// is checked with zero register accesses before phase one and
/// re-checked, with live base readbacks, immediately before each
/// unit's CONTROL write. Enabling against firmware-planted or
/// unverified bases is therefore refused, not merely documented
/// as a caller precondition. The resulting token attests CONTROL readback
/// only — STATUS running bits are not part of it; wiring that
/// relies on running buffers must check them (the QEMU smoke
/// does).
#[cfg(test)]
pub fn enable_amdvi_units_os<R: IommuUnitRegisters>(
    units: &mut [&mut R],
    owners: &mut [&mut AmdViUnitOwner],
    bases: &[AmdViBasesVerified],
    declared: &DeclaredUnits,
    extra_control_bits: u64,
    max_polls: usize,
) -> Result<OsEnabledUnits, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if extra_control_bits & !AMDVI_EXTRA_CONTROL_BITS_MASK != 0 {
        return Err(IommuError::InvalidControlBits);
    }
    let mut declared_list = [DeclaredUnit {
        segment: 0,
        register_base: 0,
        physical_address_width: 48,
    }; MAX_DETECTED_IOMMU_UNITS];
    let count = materialize_declared(declared, &mut declared_list)?;
    let declared = &declared_list[..count];
    check_declared_set(units, declared)?;
    // Phase zero (zero register accesses): every declared unit
    // needs its exclusive owner and a sealed bases token minted by
    // that owner at the unit's current generation. One missing,
    // foreign, stale or revoked token refuses the whole set.
    if owners.len() != count || bases.len() != count {
        return Err(IommuError::DeviceMismatch);
    }
    for (index, unit) in declared.iter().enumerate() {
        amdvi_owner_binds(owners[index], &*units[index], *unit)?;
        amdvi_token_binds(owners[index], &bases[index])?;
    }
    let required_bits = AMDVI_CONTROL_IOMMU_ENABLE | extra_control_bits;
    // Phase one: preflight snapshots, zero writes so far.
    let mut before = [None; MAX_DETECTED_IOMMU_UNITS];
    for (index, (regs, unit)) in units.iter_mut().zip(declared.iter()).enumerate() {
        check_unit_identity(regs, *unit)?;
        let (state, _control, _status) = snapshot_amdvi(regs, *unit)?;
        if state.firmware_enabled {
            return Err(IommuError::UnitAlreadyEnabled);
        }
        before[index] = Some(state);
    }
    // Phase two: fresh still-disabled snapshot and fresh CONTROL
    // word immediately before each write, then write and poll.
    for (index, (regs, unit)) in units.iter_mut().zip(declared.iter()).enumerate() {
        let prior = before[index].ok_or(IommuError::DeviceMismatch)?;
        let (fresh, fresh_control, _status) = snapshot_amdvi(regs, *unit)?;
        if fresh.firmware_enabled {
            return Err(IommuError::UnitAlreadyEnabled);
        }
        if fresh.extended_features != prior.extended_features
            || fresh.host_translation_levels != prior.host_translation_levels
        {
            return Err(IommuError::DeviceMismatch);
        }
        // Re-verify ownership, token currency and live bases
        // immediately before this unit's write. The owners stay
        // exclusively borrowed for the whole call, so no publish
        // or revoke for any unit in the set can run in between.
        let token = &bases[index];
        amdvi_owner_is_live(owners[index])?;
        amdvi_token_binds(owners[index], token)?;
        if regs.read64(AMDVI_REG_DEVICE_TABLE_BASE) != Ok(token.device_table_base)
            || regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE) != Ok(token.command_buffer_base)
            || regs.read64(AMDVI_REG_EVENT_LOG_BASE) != Ok(token.event_log_base)
        {
            return Err(IommuError::BasesVerificationFailed);
        }
        regs.write64(AMDVI_REG_CONTROL, fresh_control | required_bits)?;
        poll_amdvi_enabled(regs, *unit, prior, fresh_control, required_bits, max_polls)?;
    }
    // Phase three: fresh after-snapshots for the whole set. The
    // sweep must still show every bit the token claims: requested
    // enables read back set, and a previously-live event log must
    // not have dropped since the polls (`count_amdvi_os_enabled`
    // alone compares only IommuEn/EFR, so this is checked here).
    let mut after = [None; MAX_DETECTED_IOMMU_UNITS];
    for (index, (regs, unit)) in units.iter_mut().zip(declared.iter()).enumerate() {
        let prior = before[index].ok_or(IommuError::DeviceMismatch)?;
        let (state, control, _status) = snapshot_amdvi(regs, *unit)?;
        if control & required_bits != required_bits {
            return Err(IommuError::DeviceMismatch);
        }
        if prior.event_log_enabled && !state.event_log_enabled {
            return Err(IommuError::DeviceMismatch);
        }
        after[index] = Some(state);
    }
    let mut before_states = [AmdViUnitState {
        register_base: 0,
        segment: 0,
        extended_features: 0,
        host_translation_levels: 4,
        firmware_enabled: false,
        event_log_enabled: false,
    }; MAX_DETECTED_IOMMU_UNITS];
    let mut after_states = before_states;
    for index in 0..count {
        before_states[index] = before[index].ok_or(IommuError::DeviceMismatch)?;
        after_states[index] = after[index].ok_or(IommuError::DeviceMismatch)?;
    }
    let (enabled, declared_count) =
        count_amdvi_os_enabled(&before_states[..count], &after_states[..count])?;
    if enabled as usize != count {
        return Err(IommuError::DeviceMismatch);
    }
    let mut segments = [0; MAX_DETECTED_IOMMU_UNITS];
    let mut register_bases = [0; MAX_DETECTED_IOMMU_UNITS];
    let mut bindings = [UNBOUND_UNIT; MAX_DETECTED_IOMMU_UNITS];
    let mut translation_roots = [0; MAX_DETECTED_IOMMU_UNITS];
    for (index, unit) in declared.iter().enumerate() {
        segments[index] = unit.segment;
        register_bases[index] = unit.register_base;
        bindings[index] = UnitBinding {
            slot: owners[index].slot,
            epoch: owners[index].epoch,
            generation: bases[index].generation,
        };
        translation_roots[index] = bases[index].device_table_base;
    }
    Ok(OsEnabledUnits {
        enabled,
        declared: declared_count,
        family: FirmwareIommuBackend::AmdVi,
        unit_count: count,
        binding_count: count,
        segments,
        register_bases,
        bindings,
        translation_roots,
        roots_recorded: true,
        #[cfg(test)]
        fixture_current: None,
    })
}

/// Validated AMD-Vi unit metadata plus a register snapshot. `extended_features`
/// is preserved verbatim; unknown feature bits are never treated as support.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct AmdViCapabilities {
    pub register_base: u64,
    pub segment: u16,
    pub major_version: u8,
    pub minor_version: u8,
    pub extended_features: u64,
}

#[cfg(test)]
impl AmdViCapabilities {
    pub fn from_snapshot(
        register_base: u64,
        physical_address_width: u8,
        segment: u16,
        version: u32,
        extended_features: u64,
    ) -> Result<Self, IommuError> {
        validate_register_window(
            register_base,
            physical_address_width,
            AMDVI_MIN_REGISTER_WINDOW,
        )?;
        if version & !0xff != 0 || ((version >> 4) & 0x0f) == 0 {
            return Err(IommuError::InvalidRegisterVersion);
        }
        Ok(Self {
            register_base,
            segment,
            major_version: ((version >> 4) & 0x0f) as u8,
            minor_version: (version & 0x0f) as u8,
            extended_features,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct PciFunction {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

/// One ordinary, non-PASID AMD-Vi memory fault from a single event record.
/// The event log's IOMMU supplies the segment, which is outside the record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit))]
pub struct AmdViDmaFault {
    pub requester: PciFunction,
    pub domain_id: u16,
    pub address: u64,
    pub page_present: bool,
    pub access: Option<DmaAccess>,
    pub permission_denied: Option<bool>,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit))]
impl AmdViDmaFault {
    #[cfg(any(test, amdvi_unit))]
    pub fn from_event(segment: u16, bytes: &[u8; 16]) -> Result<Self, IommuError> {
        // AMD IOMMU specification 48882, section 2.5.3, figure 56.
        const IO_PAGE_FAULT: u32 = 2;
        const RESERVED_FLAGS: u32 = 0x0e00_0000;
        const TRANSLATION_REQUEST: u32 = 1 << 24;
        const PERMISSION: u32 = 1 << 22;
        const WRITE: u32 = 1 << 21;
        const PRESENT: u32 = 1 << 20;
        const INTERRUPT: u32 = 1 << 19;
        const NO_EXECUTE: u32 = 1 << 17;
        const GUEST: u32 = 1 << 16;

        let requester = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let flags = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let unsupported = RESERVED_FLAGS | TRANSLATION_REQUEST | INTERRUPT | NO_EXECUTE | GUEST;
        if requester >> 16 != 0 || flags >> 28 != IO_PAGE_FAULT || flags & unsupported != 0 {
            return Err(IommuError::InvalidEventRecord);
        }
        let page_present = flags & PRESENT != 0;
        Ok(Self {
            requester: PciFunction {
                segment,
                bus: (requester >> 8) as u8,
                device: ((requester >> 3) & 0x1f) as u8,
                function: (requester & 7) as u8,
            },
            domain_id: flags as u16,
            address: u64::from_le_bytes(bytes[8..].try_into().unwrap()),
            page_present,
            access: page_present.then_some(if flags & WRITE == 0 {
                DmaAccess::DeviceRead
            } else {
                DmaAccess::DeviceWrite
            }),
            permission_denied: page_present.then_some(flags & PERMISSION != 0),
        })
    }

    /// Require all fields to agree within one decoded record. An absent page
    /// does not carry architectural evidence of permission or access type.
    #[cfg(test)]
    pub fn proves_permission_denial(
        self,
        requester: PciFunction,
        domain_id: u16,
        address: u64,
        access: DmaAccess,
    ) -> bool {
        self.requester == requester
            && self.domain_id == domain_id
            && self.address == address
            && self.page_present
            && self.permission_denied == Some(true)
            && self.access == Some(access)
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl PciFunction {
    fn validate(self) -> Result<(), IommuError> {
        if self.device >= 32 || self.function >= 8 {
            return Err(IommuError::InvalidDevice);
        }
        Ok(())
    }
}

/// One page of hardware-format entries. Its virtual storage is page-aligned;
/// a table built over it can prove that its claimed physical address is
/// the frame behind it with `frames_identified` and a
/// [`TableFrameOracle`] (ADR-0169). Pinning stays the caller's.
#[repr(C, align(4096))]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct IommuTablePage {
    entries: [u64; 512],
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl IommuTablePage {
    pub const fn zeroed() -> Self {
        Self { entries: [0; 512] }
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl Default for IommuTablePage {
    fn default() -> Self {
        Self::zeroed()
    }
}

/// Where IOMMU table pages come from (ADR-0170). In the kernel this is
/// the physical frame allocator, reached through its direct map.
///
/// # Safety
///
/// Each page `allocate` returns must be a valid, page-aligned
/// `IommuTablePage` that nothing else reads or writes until it is
/// passed back to `release`, and the returned physical address must be
/// the frame behind it. `release` must refuse a frame it does not
/// currently hold as allocated, so a second release of one frame fails.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub unsafe trait TablePageSource {
    #[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
    fn allocate(&mut self) -> Option<(NonNull<IommuTablePage>, u64)>;
    fn release(&mut self, physical: u64) -> bool;
}

/// `N` table pages held for one DMA domain for as long as the IOMMU may
/// walk them (ADR-0170). The frames go back to their source only with
/// the release receipt of that domain's id ([`DomainIdReleased`]),
/// which exists only after the device was detached and the unit's
/// context and translation caches were flushed. Dropping the set
/// without that receipt keeps the frames out of the allocator for
/// good: a frame the IOMMU might still reach is never reused.
#[must_use = "table frames are pinned until released with the domain's receipt"]
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct PinnedTableFrames<const N: usize> {
    pages: [NonNull<IommuTablePage>; N],
    physical: [u64; N],
    target: DetachTarget,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl<const N: usize> PinnedTableFrames<N> {
    /// Take `N` zeroed pages from `source` for the domain `target`
    /// names. All or nothing: on a short or inconsistent source the
    /// pages already taken (never published) go straight back.
    pub fn acquire(
        source: &mut impl TablePageSource,
        target: DetachTarget,
    ) -> Result<Self, IommuError> {
        if N == 0 {
            return Err(IommuError::InvalidPage);
        }
        let mut pages = [NonNull::<IommuTablePage>::dangling(); N];
        let mut physical = [0_u64; N];
        for index in 0..N {
            let taken = source.allocate();
            let refusal = match taken {
                None => Some(IommuError::TableFull),
                Some((page, address)) => {
                    let duplicate = (0..index)
                        .any(|seen| physical[seen] == address || pages[seen] == page);
                    if address == 0 || address & (PAGE_SIZE - 1) != 0 || duplicate {
                        // The source broke its contract: this page is
                        // neither kept nor handed back, since giving it
                        // back could free a frame another page still is.
                        Some(IommuError::InvalidPage)
                    } else {
                        pages[index] = page;
                        physical[index] = address;
                        None
                    }
                }
            };
            if let Some(error) = refusal {
                for &address in &physical[..index] {
                    source.release(address);
                }
                return Err(error);
            }
            // SAFETY: the source hands out each page exclusively.
            unsafe { pages[index].as_ptr().write(IommuTablePage::zeroed()) };
        }
        Ok(Self { pages, physical, target })
    }

    pub const fn physical(&self) -> &[u64; N] {
        &self.physical
    }

    #[cfg(test)]
    pub const fn target(&self) -> DetachTarget {
        self.target
    }

    /// The pages' own (virtual) addresses, in the order of `physical`.
    #[cfg(test)]
    pub fn page_addresses(&self) -> [u64; N] {
        self.pages.map(|page| page.as_ptr() as u64)
    }

    /// The pages, to build tables over. Borrowing the set keeps it
    /// alive, and unreleased, for as long as any table uses them;
    /// tables built with [`DmaPageTables::pinned`] carry the set's
    /// domain so a validator can require it (ADR-0171).
    pub fn pages_mut(&mut self) -> PinnedPages<'_, N> {
        PinnedPages {
            // SAFETY: the pages are distinct (checked at acquire) and
            // owned by this set, and `&mut self` excludes every other
            // borrow.
            pages: self.pages.map(|page| unsafe { &mut *page.as_ptr() }),
            physical: self.physical,
            target: self.target,
        }
    }

    /// Give the frames back, only for this domain's release receipt.
    /// A receipt for any other domain returns the set unchanged. Yields
    /// the number of frames the source accepted.
    pub fn release(
        self,
        source: &mut impl TablePageSource,
        receipt: &DomainIdReleased,
    ) -> Result<usize, Self> {
        if receipt.target() != self.target {
            return Err(self);
        }
        Ok(self.physical.iter().filter(|&&address| source.release(address)).count())
    }
}

/// The pages of a [`PinnedTableFrames`] set on loan, with the frames
/// behind them and the domain they are pinned for (ADR-0171).
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct PinnedPages<'s, const N: usize> {
    pages: [&'s mut IommuTablePage; N],
    physical: [u64; N],
    target: DetachTarget,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl<'s, const N: usize> PinnedPages<'s, N> {
    #[cfg(test)]
    pub const fn physical(&self) -> &[u64; N] {
        &self.physical
    }

    #[cfg(test)]
    pub const fn target(&self) -> DetachTarget {
        self.target
    }

    #[cfg(test)]
    pub fn pages(&mut self) -> &mut [&'s mut IommuTablePage; N] {
        &mut self.pages
    }
}

/// AMD-Vi 32-byte device-table entries held in one physically contiguous
/// bounded table. Construct only for frames not published as an active table.
///
/// Every entry starts as the blocking entry (ADR-0175): a zeroed entry
/// has V=0, which QEMU 8.2.2 `amdvi_do_translate` passes through
/// untranslated with read and write allowed, so a zero-filled table would
/// let every device the table covers, other than the ones attached, reach
/// all of memory once the unit is enabled. Linux v6.12 never leaves a
/// covered entry at V=0 either (`clear_dte_entry` writes V|TV).
/// Interrupt routing counts over a whole device table (ADR-0179).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViInterruptAudit {
    /// Entries on the shared all-invalid table.
    pub blocking: usize,
    /// Entries on a table of their own.
    pub own: usize,
    /// Entries with IV=0, whose MSIs are forwarded untranslated.
    pub untranslated: usize,
}

#[cfg(any(test, amdvi_unit))]
pub struct AmdViDeviceTable<'a> {
    pages: &'a mut [IommuTablePage],
    physical_pages: &'a [u64],
    segment: u16,
    physical_width: u8,
}

#[cfg(any(test, amdvi_unit))]
impl<'a> AmdViDeviceTable<'a> {
    pub fn new(
        pages: &'a mut [IommuTablePage],
        physical_pages: &'a [u64],
        segment: u16,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        if pages.is_empty() || pages.len() != physical_pages.len() || pages.len() > 512 {
            return Err(IommuError::InvalidPage);
        }
        for (index, address) in physical_pages.iter().copied().enumerate() {
            validate_table_page(address, physical_width)?;
            if index != 0 && physical_pages[index - 1].checked_add(PAGE_SIZE) != Some(address) {
                return Err(IommuError::InvalidPage);
            }
        }
        for page in pages.iter_mut() {
            for entry in page.entries.chunks_exact_mut(4) {
                entry.copy_from_slice(&[AMDVI_DTE_BLOCKED, 0, 0, 0]);
            }
        }
        fence(Ordering::Release);
        Ok(Self {
            pages,
            physical_pages,
            segment,
            physical_width,
        })
    }

    pub const fn physical_address(&self) -> u64 {
        self.physical_pages[0]
    }

    /// Device ids this table covers: 128 entries per 4-KiB page.
    pub fn covered_device_ids(&self) -> usize {
        self.pages.len() * AMDVI_DTES_PER_PAGE
    }

    /// Audit readback: every entry in the table is either exactly the
    /// blocking entry or exactly a translation this OS installed, so no
    /// covered device id has V=0 (untranslated) or any other encoding.
    /// Returns the number of installed translations.
    pub fn default_deny_audit(&self) -> Option<usize> {
        let mut installed = 0usize;
        for page in self.pages.iter() {
            for entry in page.entries.chunks_exact(4) {
                if amdvi_blocked_words(entry, self.physical_width) {
                    continue;
                }
                if !amdvi_installed_translation_words(entry, self.physical_width) {
                    return None;
                }
                installed += 1;
            }
        }
        Some(installed)
    }

    /// Whether this page object is the frame its physical address
    /// names, per `oracle` (ADR-0169).
    #[cfg(test)]
    pub fn frames_identified(&self, oracle: &impl TableFrameOracle) -> bool {
        self.pages
            .iter()
            .zip(self.physical_pages)
            .all(|(page, &physical)| frame_identified(oracle, page, physical))
    }

    /// Value for the AMD-Vi device-table base register; the low size field
    /// encodes the number of 4-KiB table pages minus one.
    pub fn register_value(&self) -> u64 {
        self.physical_address() | (self.physical_pages.len() as u64 - 1)
    }

    pub fn install_translation(
        &mut self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
        permissions: DmaPermissions,
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        if domain_id == 0 {
            return Err(IommuError::InvalidDomain);
        }
        if !permissions.device_read && !permissions.device_write {
            return Err(IommuError::InvalidPermissions);
        }
        validate_table_page(root_address, self.physical_width)?;

        let device_id = (usize::from(device.bus) << 8)
            | (usize::from(device.device) << 3)
            | usize::from(device.function);
        let entry_offset = device_id * 4;
        let page_index = entry_offset / 512;
        if page_index >= self.pages.len() {
            return Err(IommuError::InvalidDevice);
        }
        let word_index = entry_offset % 512;
        if !amdvi_blocked_words(
            &self.pages[page_index].entries[word_index..word_index + 4],
            self.physical_width,
        ) {
            return Err(IommuError::EntryAlreadyPresent);
        }

        let mut dte0 =
            root_address | AMDVI_DTE_VALID | AMDVI_DTE_TRANSLATION_VALID | AMDVI_DTE_MODE_4_LEVEL;
        if permissions.device_read {
            dte0 |= AMDVI_DTE_READ;
        }
        if permissions.device_write {
            dte0 |= AMDVI_DTE_WRITE;
        }
        // Word 2 is kept: a blocked device's interrupt table stays in
        // force when it gains a translation (ADR-0177).
        self.pages[page_index].entries[word_index + 1] = u64::from(domain_id);
        self.pages[page_index].entries[word_index + 3] = 0;
        fence(Ordering::Release);
        self.pages[page_index].entries[word_index] = dte0;
        Ok(())
    }

    /// The entry for `device` is exactly an `install_translation` entry
    /// for this domain and table root, with any non-empty permission set
    /// (ADR-0154). Used by the invalidation producer, which must know the
    /// IOMMU walks these tables for this device, whatever the DTE allows.
    pub fn routes(&self, device: PciFunction, domain_id: u16, root_address: u64) -> bool {
        [(true, false), (false, true), (true, true)].into_iter().any(|(device_read, device_write)| {
            self.contains_translation(
                device,
                domain_id,
                root_address,
                DmaPermissions { device_read, device_write },
            )
        })
    }

    /// Audit readback: the device-table entry for `device` exactly
    /// matches the encoding `install_translation` would have written
    /// for this domain, root and permissions. The installer's
    /// preconditions are mirrored first — canonical device, segment
    /// match, non-zero domain, non-empty permissions, aligned root —
    /// so an out-of-range identity cannot alias another device's
    /// slot through the packed index arithmetic. Any field drift —
    /// address, flags, domain or reserved words — refuses.
    pub fn contains_translation(
        &self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
        permissions: DmaPermissions,
    ) -> bool {
        // Mirror install_translation's preconditions: an unaligned
        // root must not alias the installed entry through the flag
        // bits OR-ed into the expected word, and an invalid or
        // wrong-segment device must not alias another slot through
        // the packed device-id arithmetic.
        if domain_id == 0
            || device.validate().is_err()
            || device.segment != self.segment
            || (!permissions.device_read && !permissions.device_write)
            || validate_table_page(root_address, self.physical_width).is_err()
        {
            return false;
        }
        let device_id = (usize::from(device.bus) << 8)
            | (usize::from(device.device) << 3)
            | usize::from(device.function);
        let entry_offset = device_id * 4;
        let page_index = entry_offset / 512;
        let word_index = entry_offset % 512;
        if page_index >= self.pages.len() {
            return false;
        }
        let mut expected =
            root_address | AMDVI_DTE_VALID | AMDVI_DTE_TRANSLATION_VALID | AMDVI_DTE_MODE_4_LEVEL;
        if permissions.device_read {
            expected |= AMDVI_DTE_READ;
        }
        if permissions.device_write {
            expected |= AMDVI_DTE_WRITE;
        }
        self.pages[page_index].entries[word_index] == expected
            && self.pages[page_index].entries[word_index + 1] == u64::from(domain_id)
            && amdvi_interrupt_word_ok(self.pages[page_index].entries[word_index + 2], self.physical_width)
            && self.pages[page_index].entries[word_index + 3] == 0
    }

    /// Replace the entry that routes `device` to `domain_id` through the
    /// tables at `root_address` with the blocking entry (ADR-0156). Word 0
    /// is written first, so a concurrent walk sees either the old entry or
    /// one that grants nothing; the domain id word is cleared after it.
    /// Refuses, writing nothing, unless the entry is exactly such a route.
    /// The device-table cache still holds the old entry until an
    /// INVALIDATE_DEVTAB_ENTRY completes.
    pub fn block_translation(
        &mut self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
    ) -> Result<(), IommuError> {
        if !self.routes(device, domain_id, root_address) {
            return Err(IommuError::MappingMismatch);
        }
        let (page_index, word_index) = self.entry_slot(device).ok_or(IommuError::InvalidDevice)?;
        self.pages[page_index].entries[word_index] = AMDVI_DTE_BLOCKED;
        fence(Ordering::Release);
        // Word 2 is kept: blocking DMA must not reopen untranslated
        // interrupt delivery (ADR-0177).
        self.pages[page_index].entries[word_index + 1] = 0;
        self.pages[page_index].entries[word_index + 3] = 0;
        fence(Ordering::Release);
        Ok(())
    }

    /// Audit readback: the entry for `device` is exactly the blocking
    /// entry, with no domain id and no table root.
    pub fn is_blocked(&self, device: PciFunction) -> bool {
        if device.validate().is_err() || device.segment != self.segment {
            return false;
        }
        self.entry_slot(device).is_some_and(|(page_index, word_index)| {
            amdvi_blocked_words(
                &self.pages[page_index].entries[word_index..word_index + 4],
                self.physical_width,
            )
        })
    }

    /// Point `device`'s interrupt messages at the remapping table of
    /// `2^len_field` entries at `table` (ADR-0177): word 2 becomes
    /// IV=1, IntCtl=remap, the table root and its length, with every
    /// pass-through bit clear, so QEMU 8.2.2 `amdvi_int_remap_msi`
    /// and Linux v6.12 `set_dte_irq_entry` read the same thing. Only an
    /// entry this OS wrote (blocked or an installed translation) with
    /// no table yet takes one; words 0, 1 and 3 are left as they are.
    /// The device-table cache and any interrupt-table cache still hold
    /// the old state until INVALIDATE_DEVTAB_ENTRY and
    /// INVALIDATE_INTERRUPT_TABLE complete.
    #[cfg(any(test, feature = "qemu-amdvi-smoke"))]
    pub fn set_interrupt_table(
        &mut self,
        device: PciFunction,
        table: u64,
        len_field: u8,
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        let word2 = crate::amdvi_ir::amdvi_dte_interrupt_quad(table, len_field)
            .map_err(|_| IommuError::InvalidPage)?;
        if !amdvi_interrupt_word_ok(word2, self.physical_width) {
            return Err(IommuError::InvalidPage);
        }
        let (page_index, word_index) = self.entry_slot(device).ok_or(IommuError::InvalidDevice)?;
        let entry = &self.pages[page_index].entries[word_index..word_index + 4];
        let ours = amdvi_blocked_words(entry, self.physical_width)
            || amdvi_installed_translation_words(entry, self.physical_width);
        if !ours {
            return Err(IommuError::CorruptTable);
        }
        if entry[2] != 0 {
            return Err(IommuError::EntryAlreadyPresent);
        }
        self.pages[page_index].entries[word_index + 2] = word2;
        fence(Ordering::Release);
        Ok(())
    }

    /// Readback of `device`'s interrupt table: `Some((table,
    /// len_field))` only when word 2 is exactly a `set_interrupt_table`
    /// value and the rest of the entry is one this OS wrote.
    pub fn interrupt_table(&self, device: PciFunction) -> Option<(u64, u8)> {
        if device.validate().is_err() || device.segment != self.segment {
            return None;
        }
        let (page_index, word_index) = self.entry_slot(device)?;
        let entry = &self.pages[page_index].entries[word_index..word_index + 4];
        if !(amdvi_blocked_words(entry, self.physical_width)
            || amdvi_installed_translation_words(entry, self.physical_width))
        {
            return None;
        }
        crate::amdvi_ir::amdvi_dte_interrupt_readback(entry[2])
    }

    /// Clear `device`'s interrupt table, which must be exactly `table`.
    /// IV=0 forwards the device's MSIs untranslated again (QEMU 8.2.2
    /// `amdvi_int_remap_msi`), so callers do this only while tearing the
    /// unit down, never to block a device.
    #[cfg(any(test, feature = "qemu-amdvi-smoke"))]
    pub fn clear_interrupt_table(&mut self, device: PciFunction, table: u64) -> Result<(), IommuError> {
        let Some((current, _)) = self.interrupt_table(device) else {
            return Err(IommuError::MappingMismatch);
        };
        if current != table {
            return Err(IommuError::MappingMismatch);
        }
        let (page_index, word_index) = self.entry_slot(device).ok_or(IommuError::InvalidDevice)?;
        self.pages[page_index].entries[word_index + 2] = 0;
        fence(Ordering::Release);
        Ok(())
    }

    /// Install the shared blocking interrupt table (ADR-0179) on every
    /// covered entry except the device ids in `exempt`: word 2 becomes
    /// IV=1, IntCtl=remap, `table` and length field 9 (512 entries), so
    /// an MSI from any other device selects an IRTE with RemapEn=0 and
    /// is target-aborted (QEMU 8.2.2 `amdvi_int_remap_legacy`) instead
    /// of being forwarded untranslated at IV=0. `table` must be a
    /// 512-entry all-zero table (`amdvi_blocking_irt_ok`), which the
    /// caller audits. Every entry must be one this OS wrote with no
    /// interrupt table yet, and every exempt id must be covered; on any
    /// refusal nothing is written. Run before the unit is enabled, so
    /// no device-table cache can hold the old word 2. Returns how many
    /// entries took the table.
    pub fn block_interrupts(&mut self, table: u64, exempt: &[u16]) -> Result<usize, IommuError> {
        let word2 = crate::amdvi_ir::amdvi_dte_interrupt_quad(
            table,
            crate::amdvi_ir::AMDVI_IRT_MAX_LEN_FIELD,
        )
        .map_err(|_| IommuError::InvalidPage)?;
        if !amdvi_interrupt_word_ok(word2, self.physical_width) {
            return Err(IommuError::InvalidPage);
        }
        // The blocking table must not live inside the device table.
        let table_page = table & !(PAGE_SIZE - 1);
        if self.physical_pages.contains(&table_page) {
            return Err(IommuError::InvalidPage);
        }
        let covered = self.covered_device_ids();
        if exempt.iter().any(|&id| usize::from(id) >= covered) {
            return Err(IommuError::InvalidDevice);
        }
        for entry in self.pages.iter().flat_map(|page| page.entries.chunks_exact(4)) {
            if !(amdvi_blocked_words(entry, self.physical_width)
                || amdvi_installed_translation_words(entry, self.physical_width))
            {
                return Err(IommuError::CorruptTable);
            }
            if entry[2] != 0 {
                return Err(IommuError::EntryAlreadyPresent);
            }
        }
        let mut blocked = 0usize;
        for (page_index, page) in self.pages.iter_mut().enumerate() {
            for (slot, entry) in page.entries.chunks_exact_mut(4).enumerate() {
                let device_id = page_index * AMDVI_DTES_PER_PAGE + slot;
                if exempt.iter().any(|&id| usize::from(id) == device_id) {
                    continue;
                }
                entry[2] = word2;
                blocked += 1;
            }
        }
        fence(Ordering::Release);
        Ok(blocked)
    }

    /// Move `device`'s interrupt messages from the table at `old` to
    /// the table of `2^len_field` entries at `new` in one store of
    /// word 2 (ADR-0179), so the entry never passes through IV=0 and
    /// its MSIs are never forwarded untranslated in between. `old` must
    /// be the table the entry holds now, and `new` must differ from it.
    /// The device-table and interrupt-table caches hold the old state
    /// until INVALIDATE_DEVTAB_ENTRY and INVALIDATE_INTERRUPT_TABLE
    /// complete.
    #[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
    pub fn replace_interrupt_table(
        &mut self,
        device: PciFunction,
        old: u64,
        new: u64,
        len_field: u8,
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        let word2 = crate::amdvi_ir::amdvi_dte_interrupt_quad(new, len_field)
            .map_err(|_| IommuError::InvalidPage)?;
        if !amdvi_interrupt_word_ok(word2, self.physical_width) {
            return Err(IommuError::InvalidPage);
        }
        let Some((current, _)) = self.interrupt_table(device) else {
            return Err(IommuError::MappingMismatch);
        };
        if current != old || new == old {
            return Err(IommuError::MappingMismatch);
        }
        let (page_index, word_index) = self.entry_slot(device).ok_or(IommuError::InvalidDevice)?;
        self.pages[page_index].entries[word_index + 2] = word2;
        fence(Ordering::Release);
        Ok(())
    }

    /// Audit readback of every entry's interrupt routing (ADR-0179):
    /// `None` unless every entry is one this OS wrote and every word 2
    /// naming `blocking_table` uses length field 9. Otherwise counts
    /// the entries on the blocking table, on a table of their own, and
    /// with IV=0 (MSIs forwarded untranslated).
    pub fn interrupt_audit(&self, blocking_table: u64) -> Option<AmdViInterruptAudit> {
        let mut audit = AmdViInterruptAudit { blocking: 0, own: 0, untranslated: 0 };
        for entry in self.pages.iter().flat_map(|page| page.entries.chunks_exact(4)) {
            if !(amdvi_blocked_words(entry, self.physical_width)
                || amdvi_installed_translation_words(entry, self.physical_width))
            {
                return None;
            }
            match crate::amdvi_ir::amdvi_dte_interrupt_readback(entry[2]) {
                None => audit.untranslated += 1,
                Some((table, len)) if table == blocking_table => {
                    if len != crate::amdvi_ir::AMDVI_IRT_MAX_LEN_FIELD {
                        return None;
                    }
                    audit.blocking += 1;
                }
                Some(_) => audit.own += 1,
            }
        }
        Some(audit)
    }

    /// Whether `device` is exempt from the blocking table: its entry is
    /// one this OS wrote and word 2 is zero.
    #[cfg(any(test, feature = "qemu-amdvi-smoke"))]
    pub fn interrupts_untranslated(&self, device: PciFunction) -> bool {
        if device.validate().is_err() || device.segment != self.segment {
            return false;
        }
        self.entry_slot(device).is_some_and(|(page_index, word_index)| {
            let entry = &self.pages[page_index].entries[word_index..word_index + 4];
            (amdvi_blocked_words(entry, self.physical_width)
                || amdvi_installed_translation_words(entry, self.physical_width))
                && entry[2] == 0
        })
    }

    /// Test-only: overwrite the four words of `device`'s entry, to
    /// model an entry this OS did not write (ADR-0175).
    #[cfg(test)]
    pub fn overwrite_entry_for_test(&mut self, device: PciFunction, words: [u64; 4]) {
        let (page_index, word_index) = self.entry_slot(device).unwrap();
        self.pages[page_index].entries[word_index..word_index + 4].copy_from_slice(&words);
    }

    fn entry_slot(&self, device: PciFunction) -> Option<(usize, usize)> {
        let device_id = (usize::from(device.bus) << 8)
            | (usize::from(device.device) << 3)
            | usize::from(device.function);
        let entry_offset = device_id * 4;
        let page_index = entry_offset / 512;
        (page_index < self.pages.len()).then_some((page_index, entry_offset % 512))
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
#[cfg(any(test, amdvi_unit))]
struct AmdViCommand {
    words: [u64; 2],
}

#[cfg(any(test, amdvi_unit))]
impl AmdViCommand {
    const fn zeroed() -> Self {
        Self { words: [0; 2] }
    }
}

/// One page of 16-byte AMD-Vi command descriptors.
#[repr(C, align(4096))]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViCommandPage {
    entries: [AmdViCommand; AMDVI_COMMANDS_PER_PAGE],
}

#[cfg(any(test, amdvi_unit))]
impl AmdViCommandPage {
    #[cfg(test)]
    pub const fn zeroed() -> Self {
        Self {
            entries: [AmdViCommand::zeroed(); AMDVI_COMMANDS_PER_PAGE],
        }
    }
}

/// Bounded producer for an AMD-Vi command ring. Construct only for memory
/// owned by this ring while it is not active. The caller must read the real
/// hardware head, submit the returned tail, and separately verify completion.
#[cfg(any(test, amdvi_unit))]
pub struct AmdViCommandBuffer<'a> {
    page: &'a mut AmdViCommandPage,
    physical_address: u64,
    segment: u16,
    physical_width: u8,
    tail: u16,
}

#[cfg(any(test, amdvi_unit))]
impl<'a> AmdViCommandBuffer<'a> {
    pub fn new(
        page: &'a mut AmdViCommandPage,
        physical_address: u64,
        segment: u16,
        physical_width: u8,
        initial_tail: u16,
    ) -> Result<Self, IommuError> {
        validate_table_page(physical_address, physical_width)?;
        Self::validate_ring_offset(initial_tail)?;
        page.entries.fill(AmdViCommand::zeroed());
        Ok(Self {
            page,
            physical_address,
            segment,
            physical_width,
            tail: initial_tail,
        })
    }

    #[cfg(test)]
    pub const fn physical_address(&self) -> u64 {
        self.physical_address
    }

    /// Value for the command-buffer base register with a 4-KiB ring size.
    pub fn register_value(&self) -> u64 {
        // Bits 59:56 hold log2(number of 16-byte commands).
        self.physical_address
            | (u64::from(AMDVI_COMMANDS_PER_PAGE.trailing_zeros())
                << AMDVI_COMMAND_BUFFER_LENGTH_SHIFT)
    }

    pub const fn tail(&self) -> u16 {
        self.tail
    }

    pub fn invalidate_device_table_entry(
        &mut self,
        device: PciFunction,
        hardware_head: u16,
    ) -> Result<u16, IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        let device_id = (u64::from(device.bus) << 8)
            | (u64::from(device.device) << 3)
            | u64::from(device.function);
        self.push(
            [AMDVI_COMMAND_INVALIDATE_DEVICE_TABLE | device_id, 0],
            hardware_head,
        )
    }

    /// INVALIDATE_INTERRUPT_TABLE for one requester (ADR-0178): drops
    /// any cached remapping entries of its interrupt table, so a
    /// changed IRTE or DTE word 2 takes effect. Encoding from
    /// `amdvi_cmd_invalidate_interrupt_table` (ADR-0174). Must be
    /// followed by a completion wait before the change is relied on.
    #[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
    pub fn invalidate_interrupt_table(
        &mut self,
        device: PciFunction,
        hardware_head: u16,
    ) -> Result<u16, IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        let device_id = (u16::from(device.bus) << 8)
            | (u16::from(device.device) << 3)
            | u16::from(device.function);
        self.push(crate::amdvi_ir::amdvi_cmd_invalidate_interrupt_table(device_id), hardware_head)
    }

    /// Invalidate one 4-KiB IOVA page, including cached page-directory
    /// entries, for `domain_id`. Revocation must follow this with a
    /// completion wait before the backing frame is reused. This flushes only
    /// the IOMMU's own caches: a device with ATS enabled in its DTE also
    /// needs INVALIDATE_IOTLB_PAGES, so revocation proofs require ATS off.
    #[cfg(test)]
    pub fn invalidate_iommu_page(
        &mut self,
        domain_id: u16,
        iova: u64,
        hardware_head: u16,
    ) -> Result<u16, IommuError> {
        if domain_id == 0 {
            return Err(IommuError::InvalidDomain);
        }
        if iova & (PAGE_SIZE - 1) != 0 || iova >> 52 != 0 {
            return Err(IommuError::InvalidPage);
        }
        self.push(
            [
                AMDVI_COMMAND_INVALIDATE_IOMMU_PAGES | (u64::from(domain_id) << 32),
                iova | AMDVI_INVALIDATE_PDE,
            ],
            hardware_head,
        )
    }

    /// Invalidate every cached translation and page-directory entry of
    /// `domain_id` (S=1 with the all-ones address encoding).
    pub fn invalidate_iommu_domain(
        &mut self,
        domain_id: u16,
        hardware_head: u16,
    ) -> Result<u16, IommuError> {
        if domain_id == 0 {
            return Err(IommuError::InvalidDomain);
        }
        self.push(
            [
                AMDVI_COMMAND_INVALIDATE_IOMMU_PAGES | (u64::from(domain_id) << 32),
                0x7fff_ffff_ffff_f000 | AMDVI_INVALIDATE_PDE | AMDVI_INVALIDATE_SIZE,
            ],
            hardware_head,
        )
    }

    /// COMPLETION_WAIT storing `completion_data` at `completion_address` once
    /// every earlier command is done. It is never the ring's last command:
    /// one that stores nothing goes there first, so that a caller waiting for
    /// the head never waits for it to wrap to zero just then. QEMU 8.2.2
    /// publishes the head before it wraps it and would show the ring's size
    /// until the next command (ADR-0475).
    pub fn completion_wait(
        &mut self,
        completion_address: u64,
        completion_data: u64,
        hardware_head: u16,
    ) -> Result<u16, IommuError> {
        if completion_address == 0
            || completion_address & 7 != 0
            || completion_address
                .checked_add(7)
                .is_none_or(|end| end >= (1_u64 << self.physical_width))
        {
            return Err(IommuError::InvalidPage);
        }
        let address_field = (completion_address >> 3) << 3;
        if usize::from(self.tail) == MMIO_PAGE_SIZE - AMDVI_COMMAND_BYTES {
            self.push([AMDVI_COMMAND_COMPLETION_WAIT, 0], hardware_head)?;
        }
        self.push(
            [
                AMDVI_COMMAND_COMPLETION_WAIT | address_field | 1,
                completion_data,
            ],
            hardware_head,
        )
    }

    fn push(&mut self, words: [u64; 2], hardware_head: u16) -> Result<u16, IommuError> {
        Self::validate_ring_offset(hardware_head)?;
        let next_tail = (usize::from(self.tail) + AMDVI_COMMAND_BYTES) % MMIO_PAGE_SIZE;
        if next_tail == usize::from(hardware_head) {
            return Err(IommuError::TableFull);
        }
        let index = usize::from(self.tail) / AMDVI_COMMAND_BYTES;
        self.page.entries[index].words = words;
        fence(Ordering::Release);
        self.tail = next_tail as u16;
        Ok(self.tail)
    }

    fn validate_ring_offset(offset: u16) -> Result<(), IommuError> {
        if usize::from(offset) >= MMIO_PAGE_SIZE || usize::from(offset) % AMDVI_COMMAND_BYTES != 0 {
            return Err(IommuError::InvalidPage);
        }
        Ok(())
    }
}

/// Memory word an AMD-Vi COMPLETION_WAIT stores into. The IOMMU writes
/// it, so it is interior-mutable and read only with volatile loads.
#[repr(C, align(8))]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViCompletionWord(core::cell::UnsafeCell<u64>);

// SAFETY: the word is only accessed with volatile loads and stores; the
// producer that arms it is serialized by the exclusive unit owner.
#[cfg(any(test, amdvi_unit))]
unsafe impl Sync for AmdViCompletionWord {}

#[cfg(any(test, amdvi_unit))]
impl AmdViCompletionWord {
    #[cfg(test)]
    pub const fn new() -> Self {
        Self(core::cell::UnsafeCell::new(0))
    }

    fn store(&self, value: u64) {
        // SAFETY: aligned word owned by this cell; see `Sync` above.
        unsafe { self.0.get().write_volatile(value) };
    }

    fn load(&self) -> u64 {
        // SAFETY: aligned word owned by this cell; see `Sync` above.
        unsafe { self.0.get().read_volatile() }
    }

    /// Raw pointer for a host-test register model playing the IOMMU.
    #[cfg(test)]
    pub(crate) fn as_ptr(&self) -> *mut u64 {
        self.0.get()
    }
}

/// Value the domain invalidation's completion wait stores ("WOLFINVD").
#[cfg(any(test, amdvi_unit))]
const AMDVI_DOMAIN_INVALIDATION_MARKER: u64 = 0x5752_4f4c_4649_4e56;

/// Sealed proof that this OS issued INVALIDATE_IOMMU_PAGES for every
/// page of one exact pending request's domain (S=1, all-ones address,
/// PDE=1) followed by a COMPLETION_WAIT, on the AMD-Vi unit it owns,
/// while that unit was translating with the bases its token attests,
/// and observed the command head pass both commands and the completion
/// word hold the marker. A completion wait finishes only after every
/// earlier command, so the marker proves the invalidation finished.
///
/// Minted after the request exists, neither `Clone` nor `Copy`: one
/// invalidation completes one request. Fields are private; the only
/// production constructor is [`invalidate_amdvi_domain`] (ADR-0152).
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct AmdViDomainInvalidated {
    request: InvalidationRequest,
    register_base: u64,
    owner_epoch: u64,
    generation: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl AmdViDomainInvalidated {
    pub const fn request(&self) -> InvalidationRequest {
        self.request
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    /// Host-test fixture for the DMA policy state machine. Not compiled
    /// into the kernel.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(request: InvalidationRequest, register_base: u64) -> Self {
        Self { request, register_base, owner_epoch: 0, generation: 0 }
    }
}

/// Invalidate every cached translation of `request`'s domain on the
/// owned AMD-Vi unit and return sealed evidence that it completed.
///
/// Refuses, without writing anything: a zero poll budget; an owner that
/// is no longer live; an accessor or request for another unit; a stale
/// or foreign bases token; a ring that is not the one the token
/// published, or is for another segment; base registers that no longer
/// read back as the token says; a unit that is not translating with its
/// command buffer enabled and running (CONTROL IommuEn and CmdBufEn,
/// STATUS CmdBufRun); a command ring that is not idle (hardware head
/// equal to the tail register and to the ring's own tail); domain 0; and
/// a completion address that is zero, unaligned or beyond the ring's
/// physical width.
/// After the tail write it refuses a poll timeout (head not reaching the
/// new tail, or the completion word not holding the marker). On any
/// refusal after the tail write the caller must record the invalidation
/// as failed.
///
/// `completion_phys` must be the physical address of `completion`. It is
/// caller-supplied; a wrong address cannot forge evidence, because the
/// word is cleared before submission and only a store to it ends the
/// wait (a wrong address times out). Command encodings are the existing
/// [`AmdViCommandBuffer`] ones, which the QEMU smoke already exercises.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, amdvi_unit))]
pub fn invalidate_amdvi_domain<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device_table: &AmdViDeviceTable<'_>,
    tables: DmaTablesApplied,
    max_polls: usize,
) -> Result<AmdViDomainInvalidated, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    // ADR-0153: only a request already applied to AMD-Vi tables may be
    // invalidated, so the flush cannot run ahead of the table change.
    if tables.format() != DmaTableFormat::AmdViMode4 {
        return Err(IommuError::ForeignTable);
    }
    let request = tables.request();
    amdvi_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base || request.unit_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    if request.domain_id() == 0 {
        return Err(IommuError::InvalidDomain);
    }
    amdvi_token_binds(owner, bases)?;
    if ring.register_value() != bases.command_buffer_base || ring.segment != owner.segment {
        return Err(IommuError::BasesVerificationFailed);
    }
    if regs.read64(AMDVI_REG_DEVICE_TABLE_BASE)? != bases.device_table_base
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE)? != bases.command_buffer_base
        || regs.read64(AMDVI_REG_EVENT_LOG_BASE)? != bases.event_log_base
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    // ADR-0154: the device table must be the one the verified base
    // register names, and its entry for the request's device must route
    // the request's domain to the tables the change was applied in.
    // Otherwise the flush would complete a request for tables the IOMMU
    // never walks for this device.
    if device_table.register_value() != bases.device_table_base
        || device_table.segment != owner.segment
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    if !device_table.routes(
        request_function(request),
        request.domain_id(),
        tables.root_address(),
    ) {
        return Err(IommuError::MappingMismatch);
    }
    let control = regs.read64(AMDVI_REG_CONTROL)?;
    let status = regs.read64(AMDVI_REG_STATUS)?;
    if control == u64::MAX || status == u64::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    let running = AMDVI_CONTROL_IOMMU_ENABLE | AMDVI_CONTROL_COMMAND_BUFFER_ENABLE;
    if control & running != running || status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0 {
        return Err(IommuError::DeviceMismatch);
    }
    let head = regs.read64(AMDVI_REG_COMMAND_BUFFER_HEAD)?;
    let tail = regs.read64(AMDVI_REG_COMMAND_BUFFER_TAIL)?;
    if head != tail || tail != u64::from(ring.tail()) {
        return Err(IommuError::DeviceMismatch);
    }
    // Validate the completion address before anything enters the ring,
    // so a refused wait never leaves a half-written command behind.
    if completion_phys == 0
        || completion_phys & 7 != 0
        || completion_phys >> ring.physical_width != 0
    {
        return Err(IommuError::InvalidPage);
    }
    let head = ring.tail();
    completion.store(0);
    ring.invalidate_iommu_domain(request.domain_id(), head)?;
    let new_tail = ring.completion_wait(completion_phys, AMDVI_DOMAIN_INVALIDATION_MARKER, head)?;
    fence(Ordering::SeqCst);
    regs.write64(AMDVI_REG_COMMAND_BUFFER_TAIL, u64::from(new_tail))?;
    let mut done = false;
    for _ in 0..max_polls {
        if regs.read64(AMDVI_REG_COMMAND_BUFFER_HEAD)? == u64::from(new_tail)
            && completion.load() == AMDVI_DOMAIN_INVALIDATION_MARKER
        {
            done = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !done {
        return Err(IommuError::EnableTimeout);
    }
    fence(Ordering::SeqCst);
    Ok(AmdViDomainInvalidated {
        request,
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        generation: bases.generation,
    })
}

/// Value the detach's completion wait stores ("WOLFDETA").
#[cfg(any(test, amdvi_unit))]
const AMDVI_DOMAIN_DETACH_MARKER: u64 = 0x5752_4f4c_4644_4554;
/// Value the attach's completion wait stores.
#[cfg(any(test, protected_desktop))]
const AMDVI_DOMAIN_ATTACH_MARKER: u64 = 0x5752_4f4c_4641_5454;
/// Value the wait for a device's new interrupt table stores.
#[cfg(any(test, protected_desktop))]
const AMDVI_INTERRUPT_ROUTE_MARKER: u64 = 0x5752_4f4c_4649_4e54;

/// Sealed proof that this OS detached one retired domain's device on the
/// AMD-Vi unit it owns (ADR-0156): the device-table entry that routed
/// the device to the retired id and tables was replaced by the blocking
/// entry and read back, then INVALIDATE_DEVTAB_ENTRY for the device and
/// INVALIDATE_IOMMU_PAGES for every page of the id were issued and a
/// COMPLETION_WAIT after them stored its marker, while the unit
/// translated with the bases its token attests. Neither `Clone` nor
/// `Copy`; the only production constructor is [`detach_amdvi_domain`].
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct AmdViDomainDetached {
    target: DetachTarget,
    register_base: u64,
    owner_epoch: u64,
    generation: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl AmdViDomainDetached {
    pub const fn target(&self) -> DetachTarget {
        self.target
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    /// Host-test fixture for the allocator. Not compiled into the kernel.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(target: DetachTarget, register_base: u64) -> Self {
        Self { target, register_base, owner_epoch: 0, generation: 0 }
    }
}

/// The owned AMD-Vi unit translates with exactly the bases `bases`
/// attests, `ring` and `device_table` are those, and the command ring is
/// running and idle. Register reads only.
#[cfg(any(test, amdvi_unit))]
fn amdvi_tables_are_live<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    ring: &AmdViCommandBuffer<'_>,
    device_table: &AmdViDeviceTable<'_>,
) -> Result<(), IommuError> {
    amdvi_token_binds(owner, bases)?;
    if ring.register_value() != bases.command_buffer_base || ring.segment != owner.segment {
        return Err(IommuError::BasesVerificationFailed);
    }
    if regs.read64(AMDVI_REG_DEVICE_TABLE_BASE)? != bases.device_table_base
        || regs.read64(AMDVI_REG_COMMAND_BUFFER_BASE)? != bases.command_buffer_base
        || regs.read64(AMDVI_REG_EVENT_LOG_BASE)? != bases.event_log_base
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    if device_table.register_value() != bases.device_table_base
        || device_table.segment != owner.segment
    {
        return Err(IommuError::BasesVerificationFailed);
    }
    Ok(())
}

#[cfg(any(test, amdvi_unit))]
fn amdvi_ring_is_idle<R: IommuUnitRegisters>(
    regs: &mut R,
    ring: &AmdViCommandBuffer<'_>,
    completion_phys: u64,
) -> Result<(), IommuError> {
    let control = regs.read64(AMDVI_REG_CONTROL)?;
    let status = regs.read64(AMDVI_REG_STATUS)?;
    if control == u64::MAX || status == u64::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    let running = AMDVI_CONTROL_IOMMU_ENABLE | AMDVI_CONTROL_COMMAND_BUFFER_ENABLE;
    if control & running != running || status & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0 {
        return Err(IommuError::DeviceMismatch);
    }
    let head = regs.read64(AMDVI_REG_COMMAND_BUFFER_HEAD)?;
    let tail = regs.read64(AMDVI_REG_COMMAND_BUFFER_TAIL)?;
    if head != tail || tail != u64::from(ring.tail()) {
        return Err(IommuError::DeviceMismatch);
    }
    if completion_phys == 0
        || completion_phys & 7 != 0
        || completion_phys >> ring.physical_width != 0
    {
        return Err(IommuError::InvalidPage);
    }
    Ok(())
}

/// Append a COMPLETION_WAIT storing `marker` to what `ring` holds since the
/// unit's `head`, ring the doorbell and wait until the unit stored it.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, amdvi_unit))]
fn amdvi_run_commands<R: IommuUnitRegisters>(
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    head: u16,
    marker: u64,
    max_polls: usize,
) -> Result<(), IommuError> {
    completion.store(0);
    let new_tail = ring.completion_wait(completion_phys, marker, head)?;
    fence(Ordering::SeqCst);
    regs.write64(AMDVI_REG_COMMAND_BUFFER_TAIL, u64::from(new_tail))?;
    for _ in 0..max_polls {
        if regs.read64(AMDVI_REG_COMMAND_BUFFER_HEAD)? == u64::from(new_tail)
            && completion.load() == marker
        {
            fence(Ordering::SeqCst);
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(IommuError::EnableTimeout)
}

/// INVALIDATE_DEVTAB_ENTRY for `device`, INVALIDATE_IOMMU_PAGES for every
/// page of `domain_id`, then a COMPLETION_WAIT storing `marker`, waited for.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, amdvi_unit))]
fn amdvi_flush_entry_and_domain<R: IommuUnitRegisters>(
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device: PciFunction,
    domain_id: u16,
    marker: u64,
    max_polls: usize,
) -> Result<(), IommuError> {
    let head = ring.tail();
    ring.invalidate_device_table_entry(device, head)?;
    ring.invalidate_iommu_domain(domain_id, head)?;
    amdvi_run_commands(regs, ring, completion, completion_phys, head, marker, max_polls)
}

/// Have the owned, translating AMD-Vi unit drop what it may still hold of
/// every device id its table covers, from before that table was this one
/// (ADR-0475). Returns how many ids there are.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, protected_desktop))]
pub fn forget_amdvi_devices<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device_table: &AmdViDeviceTable<'_>,
    max_polls: usize,
) -> Result<usize, IommuError> {
    /// A quarter of the ring, so that a batch always fits.
    const AT_ONCE: usize = 64;
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    amdvi_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    amdvi_tables_are_live(owner, bases, regs, ring, device_table)?;
    let covered = device_table.covered_device_ids();
    for first in (0..covered).step_by(AT_ONCE) {
        amdvi_ring_is_idle(regs, ring, completion_phys)?;
        let head = ring.tail();
        for id in first..covered.min(first + AT_ONCE) {
            let device = PciFunction {
                segment: owner.segment,
                bus: (id >> 8) as u8,
                device: (id >> 3) as u8 & 0x1f,
                function: id as u8 & 7,
            };
            ring.invalidate_device_table_entry(device, head)?;
        }
        // Each batch has a marker of its own, never the zero stored first.
        amdvi_run_commands(regs, ring, completion, completion_phys, head, first as u64 + 1, max_polls)?;
    }
    Ok(covered)
}

/// Have the owned, translating AMD-Vi unit look a device's interrupts up in
/// the table of 512 entries at `new` from now on, no more in the one at `old`
/// (ADR-0508), and wait until it has dropped what it cached of either.
///
/// Refuses, without writing anything, a stale owner or token, a ring that is
/// not idle and a device whose interrupts are not looked up at `old`. Should
/// the unit not answer, the old table is put back; the unit may then hold
/// either until the caller has shut it down.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, protected_desktop))]
pub fn route_amdvi_interrupts<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device_table: &mut AmdViDeviceTable<'_>,
    device: PciFunction,
    (old, new): (u64, u64),
    max_polls: usize,
) -> Result<(), IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    amdvi_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    amdvi_tables_are_live(owner, bases, regs, ring, device_table)?;
    amdvi_ring_is_idle(regs, ring, completion_phys)?;
    let length = crate::amdvi_ir::AMDVI_IRT_MAX_LEN_FIELD;
    device_table.replace_interrupt_table(device, old, new, length)?;
    let head = ring.tail();
    let flushed = (|| {
        ring.invalidate_device_table_entry(device, head)?;
        ring.invalidate_interrupt_table(device, head)?;
        amdvi_run_commands(
            regs, ring, completion, completion_phys, head, AMDVI_INTERRUPT_ROUTE_MARKER, max_polls,
        )
    })();
    if flushed.is_err() {
        device_table.replace_interrupt_table(device, new, old, length)?;
    }
    flushed
}

/// Route a blocked device to `target`'s domain id and to its page tables at
/// `root_address` on the owned, translating AMD-Vi unit (ADR-0475), and wait
/// until the unit has dropped what it cached of the device and of the id.
///
/// Refuses, without writing anything, everything [`detach_amdvi_domain`]
/// refuses, a device whose entry is not the blocking one, and a device whose
/// interrupts are not blocked or remapped by a table of this OS. The entry
/// allows both directions; each leaf narrows them. A refusal after the entry
/// was written puts the blocking entry back; the unit may then hold the
/// other until the caller has shut it down.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, protected_desktop))]
pub fn attach_amdvi_domain<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device_table: &mut AmdViDeviceTable<'_>,
    target: DetachTarget,
    root_address: u64,
    max_polls: usize,
) -> Result<(), IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if target.family() != IommuFamily::AmdVi {
        return Err(IommuError::ForeignTable);
    }
    amdvi_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base || target.unit_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    amdvi_tables_are_live(owner, bases, regs, ring, device_table)?;
    let device = function_of(target.device());
    if !device_table.is_blocked(device) {
        return Err(IommuError::EntryAlreadyPresent);
    }
    if device_table.interrupt_table(device).is_none() {
        return Err(IommuError::MappingMismatch);
    }
    amdvi_ring_is_idle(regs, ring, completion_phys)?;
    let domain_id = target.domain_id();
    let both = DmaPermissions { device_read: true, device_write: true };
    device_table.install_translation(device, domain_id, root_address, both)?;
    let flushed = if device_table.contains_translation(device, domain_id, root_address, both) {
        amdvi_flush_entry_and_domain(
            regs, ring, completion, completion_phys, device, domain_id, AMDVI_DOMAIN_ATTACH_MARKER, max_polls,
        )
    } else {
        Err(IommuError::CorruptTable)
    };
    if flushed.is_err() {
        device_table.block_translation(device, domain_id, root_address)?;
    }
    flushed
}

/// Detach a retired domain's device from its id on the owned AMD-Vi unit
/// and return sealed evidence (ADR-0156).
///
/// Refuses, without writing anything, everything
/// [`invalidate_amdvi_domain`] refuses (owner, unit, token, ring, base
/// registers, translating and idle command ring, completion address),
/// a target of another IOMMU family, and a device-table entry that does
/// not route the device to the target id and `root_address`. Then it
/// writes the blocking entry and submits the three commands. Any
/// refusal after the entry was written leaves the device blocked and
/// returns no evidence, so the id stays leased.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, amdvi_unit))]
pub fn detach_amdvi_domain<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    ring: &mut AmdViCommandBuffer<'_>,
    completion: &AmdViCompletionWord,
    completion_phys: u64,
    device_table: &mut AmdViDeviceTable<'_>,
    target: DetachTarget,
    root_address: u64,
    max_polls: usize,
) -> Result<AmdViDomainDetached, IommuError> {
    if max_polls == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    if target.family() != IommuFamily::AmdVi {
        return Err(IommuError::ForeignTable);
    }
    amdvi_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base || target.unit_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    let domain_id = target.domain_id();
    if domain_id == 0 {
        return Err(IommuError::InvalidDomain);
    }
    amdvi_tables_are_live(owner, bases, regs, ring, device_table)?;
    let device = function_of(target.device());
    if !device_table.routes(device, domain_id, root_address) {
        return Err(IommuError::MappingMismatch);
    }
    amdvi_ring_is_idle(regs, ring, completion_phys)?;
    device_table.block_translation(device, domain_id, root_address)?;
    if !device_table.is_blocked(device) {
        return Err(IommuError::CorruptTable);
    }
    amdvi_flush_entry_and_domain(
        regs, ring, completion, completion_phys, device, domain_id, AMDVI_DOMAIN_DETACH_MARKER, max_polls,
    )?;
    Ok(AmdViDomainDetached {
        target,
        register_base: owner.register_base,
        owner_epoch: owner.epoch,
        generation: bases.generation,
    })
}

/// One page of 16-byte AMD-Vi event-log records written by the IOMMU.
#[repr(C, align(4096))]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViEventPage {
    entries: [[u8; AMDVI_EVENT_BYTES]; AMDVI_EVENTS_PER_PAGE],
}

#[cfg(any(test, amdvi_unit))]
impl AmdViEventPage {
    #[cfg(test)]
    pub const fn zeroed() -> Self {
        Self {
            entries: [[0; AMDVI_EVENT_BYTES]; AMDVI_EVENTS_PER_PAGE],
        }
    }
}

/// One record drained from the AMD-Vi event log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub enum AmdViEvent {
    /// An ordinary I/O page fault that the decoder fully understands.
    DmaFault(AmdViDmaFault),
    /// Any other record, including command, invalidation-timeout and
    /// table-hardware errors and page faults with unsupported flags. A
    /// revocation proof must treat any such record as a failed proof.
    Other([u8; AMDVI_EVENT_BYTES]),
}

/// Bounded consumer for a 4-KiB AMD-Vi event log (256 records). Construct
/// only for memory owned by this log while it is not active. The caller
/// reads the hardware tail register with a volatile MMIO read immediately
/// before each call, drains records, then writes `head()` back to the head
/// register. The page is never borrowed as a Rust reference while the IOMMU
/// may write it by DMA; every access goes through a raw pointer. An overflow
/// in the status register means records were lost and no proof may rely on
/// what remains.
#[cfg(any(test, amdvi_unit))]
pub struct AmdViEventLog<'a> {
    page: NonNull<AmdViEventPage>,
    physical_address: u64,
    segment: u16,
    head: u16,
    _page: PhantomData<&'a mut AmdViEventPage>,
}

#[cfg(any(test, amdvi_unit))]
impl<'a> AmdViEventLog<'a> {
    pub fn new(
        page: &'a mut AmdViEventPage,
        physical_address: u64,
        segment: u16,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        validate_table_page(physical_address, physical_width)?;
        let page = NonNull::from(page);
        for index in 0..AMDVI_EVENTS_PER_PAGE {
            // SAFETY: the page is exclusively borrowed for `'a` and `index`
            // is below the entry count.
            unsafe {
                core::ptr::write_volatile(
                    core::ptr::addr_of_mut!((*page.as_ptr()).entries[index]),
                    [0; AMDVI_EVENT_BYTES],
                );
            }
        }
        fence(Ordering::Release);
        Ok(Self {
            page,
            physical_address,
            segment,
            head: 0,
            _page: PhantomData,
        })
    }

    #[cfg(test)]
    pub const fn physical_address(&self) -> u64 {
        self.physical_address
    }

    /// Value for the event-log base register with a 4-KiB log.
    pub fn register_value(&self) -> u64 {
        // Bits 59:56 hold log2(number of 16-byte records).
        self.physical_address
            | (u64::from(AMDVI_EVENTS_PER_PAGE.trailing_zeros()) << AMDVI_EVENT_LOG_LENGTH_SHIFT)
    }

    /// Software head offset to write back after draining.
    pub const fn head(&self) -> u16 {
        self.head
    }

    /// Number of unread records between the software head and `tail`.
    pub fn pending(&self, hardware_tail: u64) -> Result<usize, IommuError> {
        let tail = Self::validate_tail(hardware_tail)?;
        let distance =
            (usize::from(tail) + MMIO_PAGE_SIZE - usize::from(self.head)) % MMIO_PAGE_SIZE;
        Ok(distance / AMDVI_EVENT_BYTES)
    }

    /// Consume the oldest unread record, or `None` when the head has reached
    /// the hardware tail. At most 255 records can be pending in a 4-KiB log.
    /// A tail with reserved bits set is rejected and consumes nothing.
    pub fn next_record(
        &mut self,
        hardware_tail: u64,
    ) -> Result<Option<[u8; AMDVI_EVENT_BYTES]>, IommuError> {
        let tail = Self::validate_tail(hardware_tail)?;
        if tail == self.head {
            return Ok(None);
        }
        // Orders the record read after the caller's volatile tail read.
        fence(Ordering::Acquire);
        let index = usize::from(self.head) / AMDVI_EVENT_BYTES;
        // SAFETY: `index` is below the entry count and the page is owned by
        // this log for `'a`. The read is volatile through a raw pointer
        // because the IOMMU writes the record by DMA.
        let record = unsafe {
            core::ptr::read_volatile(core::ptr::addr_of!((*self.page.as_ptr()).entries[index]))
        };
        self.head = ((usize::from(self.head) + AMDVI_EVENT_BYTES) % MMIO_PAGE_SIZE) as u16;
        Ok(Some(record))
    }

    /// Consume the oldest unread record and classify it. Records that are
    /// not ordinary I/O page faults are returned raw, never dropped.
    pub fn next_event(&mut self, hardware_tail: u64) -> Result<Option<AmdViEvent>, IommuError> {
        Ok(self.next_record(hardware_tail)?.map(|record| {
            match AmdViDmaFault::from_event(self.segment, &record) {
                Ok(fault) => AmdViEvent::DmaFault(fault),
                Err(_) => AmdViEvent::Other(record),
            }
        }))
    }

    fn validate_tail(hardware_tail: u64) -> Result<u16, IommuError> {
        if hardware_tail >= MMIO_PAGE_SIZE as u64
            || !hardware_tail.is_multiple_of(AMDVI_EVENT_BYTES as u64)
        {
            return Err(IommuError::InvalidEventTail);
        }
        Ok(hardware_tail as u16)
    }

    #[cfg(test)]
    fn record_for_test(&self, offset: usize) -> [u8; AMDVI_EVENT_BYTES] {
        // SAFETY: test-only access to an owned page with no DMA writer.
        unsafe { (*self.page.as_ptr()).entries[offset / AMDVI_EVENT_BYTES] }
    }

    #[cfg(test)]
    fn write_record_for_test(&mut self, offset: usize, record: [u8; AMDVI_EVENT_BYTES]) {
        // SAFETY: test-only access to an owned page with no DMA writer.
        unsafe { (*self.page.as_ptr()).entries[offset / AMDVI_EVENT_BYTES] = record };
    }
}

/// One ordinary AMD-Vi DMA fault that the owned unit's own event log
/// reported (ADR-0181). Fields are private and the only production
/// constructor is [`drain_amdvi_dma_faults`], which first checks that the
/// log is the one this owner published for this unit. Not `Clone` or
/// `Copy`: a record blames a driver once. A driver supervisor accepts a
/// DMA fault only in this form, never as a caller's bare report.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit))]
pub struct AmdViLoggedFault {
    fault: AmdViDmaFault,
    register_base: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit))]
impl AmdViLoggedFault {
    #[cfg(any(test, amdvi_unit))]
    pub const fn fault(&self) -> AmdViDmaFault {
        self.fault
    }

    /// Register base of the unit whose event log held the record.
    #[cfg(any(test, amdvi_unit))]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    /// Host-test fixture for driver supervisor tests.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(fault: AmdViDmaFault, register_base: u64) -> Self {
        Self { fault, register_base }
    }
}

/// What one [`drain_amdvi_dma_faults`] call consumed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub struct AmdViFaultDrain {
    /// Ordinary DMA faults handed to the sink.
    pub faults: usize,
    /// Every other record (command, invalidation-timeout, table errors,
    /// page faults with unsupported flags). Counted, never blamed on a
    /// driver.
    pub other: usize,
    /// The status register reported a lost record before the drain;
    /// what remains is incomplete.
    pub overflowed: bool,
    /// Records were still pending when `max_records` ran out.
    pub truncated: bool,
}

/// Drain up to `max_records` records from the owned unit's event log and
/// hand each ordinary DMA fault to `sink` as an [`AmdViLoggedFault`]
/// (ADR-0181). Refuses, with no register write and nothing consumed,
/// unless the owner is live, the accessor and token are this owner's,
/// and the log is the one the token published (its register value and
/// the live event-log base register both equal the token's). Reads
/// STATUS and the event-log tail, consumes records, then writes the new
/// head back. Does not clear the overflow bit.
#[cfg(any(test, amdvi_unit))]
pub fn drain_amdvi_dma_faults<R: IommuUnitRegisters>(
    owner: &AmdViUnitOwner,
    bases: &AmdViBasesVerified,
    regs: &mut R,
    log: &mut AmdViEventLog<'_>,
    max_records: usize,
    mut sink: impl FnMut(AmdViLoggedFault),
) -> Result<AmdViFaultDrain, IommuError> {
    if max_records == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    amdvi_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    amdvi_token_binds(owner, bases)?;
    if log.register_value() != bases.event_log_base || log.segment != owner.segment {
        return Err(IommuError::BasesVerificationFailed);
    }
    if regs.read64(AMDVI_REG_EVENT_LOG_BASE)? != bases.event_log_base {
        return Err(IommuError::BasesVerificationFailed);
    }
    let status = regs.read64(AMDVI_REG_STATUS)?;
    let tail = regs.read64(AMDVI_REG_EVENT_LOG_TAIL)?;
    if status == u64::MAX || tail == u64::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    let mut drain = AmdViFaultDrain {
        overflowed: status & AMDVI_STATUS_EVENT_OVERFLOW != 0,
        ..AmdViFaultDrain::default()
    };
    // An invalid tail fails the first `next_event`, before anything
    // is consumed or the head is written.
    for _ in 0..max_records {
        match log.next_event(tail)? {
            None => break,
            Some(AmdViEvent::DmaFault(fault)) => {
                drain.faults += 1;
                sink(AmdViLoggedFault { fault, register_base: owner.register_base });
            }
            Some(AmdViEvent::Other(_)) => drain.other += 1,
        }
    }
    drain.truncated = log.pending(tail)? != 0;
    regs.write64(AMDVI_REG_EVENT_LOG_HEAD, u64::from(log.head()))?;
    Ok(drain)
}

/// One VT-d primary fault record that the owned unit reported in its
/// fault-recording registers (ADR-0182). The record carries no domain id:
/// VT-d names the requester (source id), the page and the access only.
/// Fields are private and the only production constructor is
/// [`drain_vtd_dma_faults`]; not `Clone` or `Copy`.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub struct VtdLoggedFault {
    requester: PciFunction,
    address: u64,
    access: DmaAccess,
    reason: u8,
    register_base: u64,
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl VtdLoggedFault {
    pub const fn requester(&self) -> PciFunction {
        self.requester
    }

    /// Faulting page address (bits 11:0 clear).
    pub const fn address(&self) -> u64 {
        self.address
    }

    pub const fn access(&self) -> DmaAccess {
        self.access
    }

    /// The unit's fault reason code (FR field).
    pub const fn reason(&self) -> u8 {
        self.reason
    }

    #[cfg(test)]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    /// Host-test fixture for driver supervisor tests.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(requester: PciFunction, register_base: u64) -> Self {
        Self { requester, address: 0x4000, access: DmaAccess::DeviceRead, reason: 6, register_base }
    }
}

/// A DMA fault record from either IOMMU family, as the driver supervisor
/// takes it (ADR-0181, ADR-0182).
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub enum LoggedDmaFault {
    AmdVi(AmdViLoggedFault),
    Vtd(VtdLoggedFault),
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit))]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl LoggedDmaFault {
    pub const fn family(&self) -> IommuFamily {
        match self {
            Self::AmdVi(_) => IommuFamily::AmdVi,
            Self::Vtd(_) => IommuFamily::IntelVtd,
        }
    }

    pub const fn register_base(&self) -> u64 {
        match self {
            Self::AmdVi(fault) => fault.register_base,
            Self::Vtd(fault) => fault.register_base,
        }
    }

    pub const fn requester(&self) -> PciFunction {
        match self {
            Self::AmdVi(fault) => fault.fault.requester,
            Self::Vtd(fault) => fault.requester,
        }
    }

    /// The domain id the record names; VT-d records name none.
    pub const fn domain_id(&self) -> Option<u16> {
        match self {
            Self::AmdVi(fault) => Some(fault.fault.domain_id),
            Self::Vtd(_) => None,
        }
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit))]
impl From<AmdViLoggedFault> for LoggedDmaFault {
    fn from(fault: AmdViLoggedFault) -> Self {
        Self::AmdVi(fault)
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl From<VtdLoggedFault> for LoggedDmaFault {
    fn from(fault: VtdLoggedFault) -> Self {
        Self::Vtd(fault)
    }
}

/// What one [`drain_vtd_dma_faults`] call consumed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub struct VtdFaultDrain {
    /// Records handed to the sink.
    pub faults: usize,
    /// Records with a PASID (PP=1), which this OS does not use. Cleared
    /// and counted, never blamed on a driver.
    pub other: usize,
    /// FSTS.PFO was set: a fault was lost. Cleared after the drain.
    pub overflowed: bool,
    /// A record was still pending when `max_records` ran out.
    pub truncated: bool,
}

// VT-d fault recording (VT-d spec 11.4.9, 11.4.14). Every field used here
// is defined the same way by QEMU 8.2.2 intel_iommu_internal.h (VTD_CAP_FRO,
// VTD_CAP_NFR, VTD_FSTS_*, VTD_FRCD_*) and Linux 6.12 intel-iommu.h
// (cap_fault_reg_offset, cap_num_fault_regs, DMA_FSTS_*, DMA_FRCD_F,
// dma_frcd_type, dma_frcd_fault_reason, dma_frcd_source_id,
// dma_frcd_pasid_present, dma_frcd_page_addr).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FSTS_PFO: u32 = 1;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FSTS_PPF: u32 = 1 << 1;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FSTS_FRI_SHIFT: u32 = 8;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FRCD_FAULT: u64 = 1 << 63;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FRCD_READ: u64 = 1 << 62;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FRCD_PASID_PRESENT: u64 = 1 << 31;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FRCD_REASON_SHIFT: u32 = 32;
/// Linux clears F with a 32-bit write of bit 31 at record + 12.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_FRCD_CLEAR_FAULT_DWORD: u32 = 1 << 31;

/// Fault-recording register offset and count from CAP (FRO, NFR).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
fn vtd_fault_recording(cap: u64) -> Result<(u64, usize), IommuError> {
    let offset = ((cap >> 24) & 0x3ff) * 16;
    let count = ((cap >> 40) & 0xff) as usize + 1;
    if offset < 0x100 || offset + count as u64 * 16 > MMIO_PAGE_SIZE as u64 {
        return Err(IommuError::DeviceMismatch);
    }
    Ok((offset, count))
}

/// Drain up to `max_records` primary fault records from the owned VT-d
/// unit and hand each to `sink` as a [`VtdLoggedFault`] (ADR-0182).
/// Refuses, with no register write, unless the owner is live, the accessor
/// and root-table token are this owner's, and RTADDR still reads back the
/// token's root table, so every record was raised while the unit walked
/// this OS's tables. Starts at FSTS.FRI and wraps through the CAP.NFR
/// records; reads each record before clearing its F bit; clears FSTS.PFO
/// after the drain when it was set.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub fn drain_vtd_dma_faults<R: IommuUnitRegisters>(
    owner: &VtdUnitOwner,
    root: &VtdRootTableVerified,
    regs: &mut R,
    max_records: usize,
    mut sink: impl FnMut(VtdLoggedFault),
) -> Result<VtdFaultDrain, IommuError> {
    if max_records == 0 {
        return Err(IommuError::InvalidPollBudget);
    }
    vtd_owner_is_live(owner)?;
    if regs.register_base() != owner.register_base {
        return Err(IommuError::DeviceMismatch);
    }
    vtd_token_binds(owner, root)?;
    if regs.read64(VTD_REG_RTADDR)? != root.root_table_address {
        return Err(IommuError::BasesVerificationFailed);
    }
    let cap = regs.read64(VTD_REG_CAP)?;
    let fsts = regs.read32(VTD_REG_FSTS)?;
    if cap == u64::MAX || fsts == u32::MAX {
        return Err(IommuError::UnresponsiveRegisters);
    }
    let (offset, count) = vtd_fault_recording(cap)?;
    let first = ((fsts >> VTD_FSTS_FRI_SHIFT) & 0xff) as usize;
    if first >= count {
        return Err(IommuError::DeviceMismatch);
    }
    let mut drain = VtdFaultDrain { overflowed: fsts & VTD_FSTS_PFO != 0, ..VtdFaultDrain::default() };
    if fsts & VTD_FSTS_PPF != 0 {
        let record_at = |slot: usize| offset + (slot % count) as u64 * 16;
        let mut consumed = 0;
        while consumed < count {
            let at = record_at(first + consumed);
            let high = regs.read64(at + 8)?;
            if high & VTD_FRCD_FAULT == 0 {
                break;
            }
            if consumed == max_records {
                drain.truncated = true;
                break;
            }
            let low = regs.read64(at)?;
            regs.write32(at + 12, VTD_FRCD_CLEAR_FAULT_DWORD)?;
            consumed += 1;
            if high & VTD_FRCD_PASID_PRESENT != 0 {
                drain.other += 1;
                continue;
            }
            let source = high as u16;
            drain.faults += 1;
            sink(VtdLoggedFault {
                requester: PciFunction {
                    segment: owner.segment,
                    bus: (source >> 8) as u8,
                    device: ((source >> 3) & 0x1f) as u8,
                    function: (source & 7) as u8,
                },
                address: low & !0xfff,
                access: if high & VTD_FRCD_READ != 0 {
                    DmaAccess::DeviceRead
                } else {
                    DmaAccess::DeviceWrite
                },
                reason: (high >> VTD_FRCD_REASON_SHIFT) as u8,
                register_base: owner.register_base,
            });
        }
    }
    if drain.overflowed {
        regs.write32(VTD_REG_FSTS, VTD_FSTS_PFO)?;
    }
    Ok(drain)
}

/// The authority on which physical frame backs a table page object
/// (ADR-0169). The kernel's implementation is the physical frame
/// allocator: its direct-map offset is the one the bootloader handed
/// it, a frame counts as held only when it is a managed, allocated,
/// non-metadata frame, and a page object is identified with physical
/// address `p` only when it lives at exactly the direct-map offset
/// plus `p` and the allocator holds `p`. Then the frame the IOMMU
/// walks is the memory this OS reads and writes.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub trait TableFrameOracle {
    /// Whether the page object at `virtual_address` is the frame at
    /// `physical`, and that frame is held for it.
    fn backs(&self, virtual_address: u64, physical: u64) -> bool;
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
fn frame_identified(
    oracle: &impl TableFrameOracle,
    page: &IommuTablePage,
    physical: u64,
) -> bool {
    oracle.backs(page as *const IommuTablePage as u64, physical)
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
fn validate_table_page(address: u64, width: u8) -> Result<(), IommuError> {
    if !(32..=52).contains(&width) {
        return Err(IommuError::InvalidPhysicalAddressWidth);
    }
    if address == 0
        || address & (PAGE_SIZE - 1) != 0
        || address
            .checked_add(PAGE_SIZE - 1)
            .is_none_or(|end| end >= (1_u64 << width))
    {
        return Err(IommuError::InvalidPage);
    }
    Ok(())
}

/// Intel VT-d legacy-format root-entry page. Its low quadword holds the
/// context-table pointer and its high quadword is reserved.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdRootTable<'a> {
    page: &'a mut IommuTablePage,
    physical_address: u64,
    segment: u16,
    physical_width: u8,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl<'a> VtdRootTable<'a> {
    pub fn new(
        page: &'a mut IommuTablePage,
        physical_address: u64,
        segment: u16,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        validate_table_page(physical_address, physical_width)?;
        Ok(Self {
            page,
            physical_address,
            segment,
            physical_width,
        })
    }

    pub const fn physical_address(&self) -> u64 {
        self.physical_address
    }

    /// Whether this page object is the frame its physical address
    /// names, per `oracle` (ADR-0169).
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub fn frames_identified(&self, oracle: &impl TableFrameOracle) -> bool {
        frame_identified(oracle, self.page, self.physical_address)
    }

    /// The page object, for host tests that build frame maps.
    #[cfg(test)]
    pub fn page_for_test(&self) -> &IommuTablePage {
        self.page
    }

    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub fn install_context_table(
        &mut self,
        bus: u8,
        context: &VtdContextTable<'_>,
    ) -> Result<(), IommuError> {
        if context.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        validate_table_page(context.physical_address, self.physical_width)?;
        let low_index = usize::from(bus) * 2;
        if self.page.entries[low_index] & ENTRY_PRESENT != 0 {
            return Err(IommuError::EntryAlreadyPresent);
        }
        self.page.entries[low_index + 1] = 0;
        self.page.entries[low_index] = context.physical_address & ADDRESS_MASK;
        fence(Ordering::Release);
        self.page.entries[low_index] |= ENTRY_PRESENT;
        Ok(())
    }

    pub fn contains_context_table(&self, bus: u8, address: u64) -> bool {
        let low_index = usize::from(bus) * 2;
        self.page.entries[low_index] & ENTRY_PRESENT != 0
            && self.page.entries[low_index] & ADDRESS_MASK == (address & ADDRESS_MASK)
            && self.page.entries[low_index + 1] == 0
    }
}

/// Per-bus Intel VT-d context-entry page, bound to one PCI segment.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct VtdContextTable<'a> {
    page: &'a mut IommuTablePage,
    physical_address: u64,
    segment: u16,
    physical_width: u8,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl<'a> VtdContextTable<'a> {
    pub fn new(
        page: &'a mut IommuTablePage,
        physical_address: u64,
        segment: u16,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        validate_table_page(physical_address, physical_width)?;
        Ok(Self {
            page,
            physical_address,
            segment,
            physical_width,
        })
    }

    pub const fn physical_address(&self) -> u64 {
        self.physical_address
    }

    /// Whether this page object is the frame its physical address
    /// names, per `oracle` (ADR-0169).
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub fn frames_identified(&self, oracle: &impl TableFrameOracle) -> bool {
        frame_identified(oracle, self.page, self.physical_address)
    }

    /// The page object, for host tests that build frame maps.
    #[cfg(test)]
    pub fn page_for_test(&self) -> &IommuTablePage {
        self.page
    }

    pub fn install_second_level(
        &mut self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        if domain_id == 0 {
            return Err(IommuError::InvalidDomain);
        }
        validate_table_page(root_address, self.physical_width)?;

        let slot = (usize::from(device.device) * 8 + usize::from(device.function)) * 2;
        if self.page.entries[slot] & ENTRY_PRESENT != 0 {
            return Err(IommuError::EntryAlreadyPresent);
        }
        // TT=00 selects second-level multi-level translation. AW=2 selects a
        // 48-bit, four-level page walk; DID occupies bits 23:8 of word 1.
        self.page.entries[slot] = root_address & ADDRESS_MASK;
        self.page.entries[slot + 1] = 2 | (u64::from(domain_id) << 8);
        fence(Ordering::Release);
        self.page.entries[slot] |= ENTRY_PRESENT;
        Ok(())
    }

    /// Audit readback: the context entry for `device` exactly matches
    /// the encoding `install_second_level` would have written for
    /// this domain and second-level root. Any field drift — address,
    /// DID, AW, TT or present bit — refuses.
    ///
    /// Precondition: a context table is one bus's page and this audit
    /// is bus-agnostic (mirroring the installer); it proves an entry
    /// for dev/fn within this page only. Callers claiming evidence
    /// for a specific device must pair it with the root→context
    /// binding (`VtdRootTable::contains_context_table`) for that
    /// device's bus, as the VT-d smoke does.
    pub fn contains_second_level(
        &self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
    ) -> bool {
        if device.validate().is_err()
            || device.segment != self.segment
            || domain_id == 0
            || validate_table_page(root_address, self.physical_width).is_err()
        {
            return false;
        }
        let slot = (usize::from(device.device) * 8 + usize::from(device.function)) * 2;
        self.page.entries[slot] == (root_address & ADDRESS_MASK) | ENTRY_PRESENT
            && self.page.entries[slot + 1] == 2 | (u64::from(domain_id) << 8)
    }

    /// Clear the context entry that routes `device` to `domain_id`
    /// through the second-level tables at `root_address` (ADR-0156). The
    /// present bit is cleared first, so a concurrent walk sees either the
    /// old entry or a not-present one; the domain id word is cleared
    /// after it. Refuses, writing nothing, unless the entry is exactly
    /// such a route. The context cache still holds the old entry until a
    /// context-cache invalidation completes.
    pub fn remove_second_level(
        &mut self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
    ) -> Result<(), IommuError> {
        if !self.contains_second_level(device, domain_id, root_address) {
            return Err(IommuError::MappingMismatch);
        }
        let slot = (usize::from(device.device) * 8 + usize::from(device.function)) * 2;
        self.page.entries[slot] &= !ENTRY_PRESENT;
        fence(Ordering::Release);
        self.page.entries[slot + 1] = 0;
        self.page.entries[slot] = 0;
        fence(Ordering::Release);
        Ok(())
    }

    /// Audit readback: the context entry for `device` is all zero (not
    /// present, no domain id, no table root).
    pub fn is_absent(&self, device: PciFunction) -> bool {
        if device.validate().is_err() || device.segment != self.segment {
            return false;
        }
        let slot = (usize::from(device.device) * 8 + usize::from(device.function)) * 2;
        self.page.entries[slot] == 0 && self.page.entries[slot + 1] == 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct DmaPermissions {
    pub device_read: bool,
    pub device_write: bool,
}

/// Hardware encoding of a four-level DMA page-table hierarchy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub enum DmaTableFormat {
    /// Intel VT-d second-level tables: bit 0 read, bit 1 write.
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    VtdSecondLevel,
    /// AMD-Vi I/O page tables for DTE mode 4 (48-bit IOVA): bit 0 present,
    /// bits 11:9 next level, bit 61 IR, bit 62 IW (spec 48882, 2.2.3).
    #[cfg(any(test, amdvi_unit))]
    AmdViMode4,
}

#[cfg(any(test, amdvi_unit))]
const AMDVI_PTE_PRESENT: u64 = 1;
#[cfg(any(test, amdvi_unit))]
const AMDVI_PTE_NEXT_LEVEL_SHIFT: u32 = 9;
#[cfg(any(test, amdvi_unit))]
const AMDVI_PTE_READ: u64 = 1 << 61;
#[cfg(any(test, amdvi_unit))]
const AMDVI_PTE_WRITE: u64 = 1 << 62;

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl DmaTableFormat {
    /// Directory entry in the table at `depth` (0 = root) pointing at the
    /// next table. AMD-Vi ANDs permissions along the walk, so directories
    /// grant both and the leaf restricts.
    fn directory(self, address: u64, depth: usize) -> u64 {
        // A four-level hierarchy: a directory sits at depth 0 to 2.
        debug_assert!(depth < 3, "directory below the last table level");
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::VtdSecondLevel => address | SL_PERMISSIONS,
            #[cfg(any(test, amdvi_unit))]
            Self::AmdViMode4 => {
                address
                    | AMDVI_PTE_PRESENT
                    | (((3 - depth) as u64) << AMDVI_PTE_NEXT_LEVEL_SHIFT)
                    | AMDVI_PTE_READ
                    | AMDVI_PTE_WRITE
            }
        }
    }

    fn leaf_flags(self, permissions: DmaPermissions) -> u64 {
        let (read, write, present) = match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::VtdSecondLevel => (ENTRY_READ, ENTRY_WRITE, 0),
            #[cfg(any(test, amdvi_unit))]
            Self::AmdViMode4 => (AMDVI_PTE_READ, AMDVI_PTE_WRITE, AMDVI_PTE_PRESENT),
        };
        let access = (u64::from(permissions.device_read) * read)
            | (u64::from(permissions.device_write) * write);
        if access == 0 { 0 } else { access | present }
    }

    fn leaf_present(self, leaf: u64) -> bool {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::VtdSecondLevel => leaf & SL_PERMISSIONS != 0,
            #[cfg(any(test, amdvi_unit))]
            Self::AmdViMode4 => leaf & AMDVI_PTE_PRESENT != 0,
        }
    }

    #[cfg(any(test, vtd_driver_proof, amdvi_driver_proof))]
    fn leaf_allows(self, leaf: u64, access: DmaAccess) -> bool {
        let (read, write) = match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::VtdSecondLevel => (ENTRY_READ, ENTRY_WRITE),
            #[cfg(any(test, amdvi_unit))]
            Self::AmdViMode4 => (AMDVI_PTE_READ, AMDVI_PTE_WRITE),
        };
        match access {
            DmaAccess::DeviceRead => leaf & read != 0,
            DmaAccess::DeviceWrite => leaf & write != 0,
        }
    }
}

/// The PCI function a ledger request names, in backend terms.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
fn request_function(request: InvalidationRequest) -> PciFunction {
    let device = request.device();
    PciFunction {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    }
}

/// Proof that one ledger request is already reflected in a device's DMA
/// page tables (ADR-0153). Only [`DmaPageTables::apply`] mints it, and the
/// backend invalidation producers consume it, so an invalidation can only
/// follow the table change it is meant to make visible. Not `Clone`.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct DmaTablesApplied {
    request: InvalidationRequest,
    root: u64,
    format: DmaTableFormat,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl DmaTablesApplied {
    pub const fn request(&self) -> InvalidationRequest {
        self.request
    }

    /// Physical address of the top-level table the change was made in.
    pub const fn root_address(&self) -> u64 {
        self.root
    }

    pub const fn format(&self) -> DmaTableFormat {
        self.format
    }

    /// Host-test fixture for producer tests that do not exercise tables.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(request: InvalidationRequest) -> Self {
        let format = match request.family() {
            IommuFamily::IntelVtd => DmaTableFormat::VtdSecondLevel,
            IommuFamily::AmdVi => DmaTableFormat::AmdViMode4,
        };
        Self { request, root: 0x1000, format }
    }
}

/// Most table pages one [`DmaPageTables`] may own, so that
/// [`DmaPageTables::installed_exactly`] can keep its reach bitmap on
/// the stack.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub const MAX_DMA_TABLE_PAGES: usize = 4096;

/// Device-bound four-level DMA page-table builder. Supplied frames are
/// caller-owned, pinned 4-KiB pages; this builder never activates them.
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub struct DmaPageTables<'a> {
    format: DmaTableFormat,
    device: PciFunction,
    pages: &'a mut [&'a mut IommuTablePage],
    physical_pages: &'a [u64],
    used_pages: usize,
    physical_width: u8,
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    pinned_for: Option<DetachTarget>,
}

#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
impl<'a> DmaPageTables<'a> {
    /// Tables over a pinned set's pages (ADR-0171). They record the
    /// domain the set is pinned for; the frames cannot go back to their
    /// source while these tables borrow them. Whether that domain is the
    /// one being validated is the validator's check, not this one's.
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    pub fn pinned<const N: usize>(
        format: DmaTableFormat,
        device: PciFunction,
        pinned: &'a mut PinnedPages<'a, N>,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        let PinnedPages { pages, physical, target } = pinned;
        let target = *target;
        let mut tables = Self::with_format(format, device, pages, physical, physical_width)?;
        tables.pinned_for = Some(target);
        Ok(tables)
    }

    /// The domain these tables' frames are pinned for, if they were
    /// built over a pinned set.
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    pub const fn pinned_for(&self) -> Option<DetachTarget> {
        self.pinned_for
    }

    /// VT-d second-level tables.
    #[cfg(test)]
    pub fn new(
        device: PciFunction,
        pages: &'a mut [&'a mut IommuTablePage],
        physical_pages: &'a [u64],
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        Self::with_format(
            DmaTableFormat::VtdSecondLevel,
            device,
            pages,
            physical_pages,
            physical_width,
        )
    }

    pub fn with_format(
        format: DmaTableFormat,
        device: PciFunction,
        pages: &'a mut [&'a mut IommuTablePage],
        physical_pages: &'a [u64],
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        device.validate()?;
        if pages.is_empty() || pages.len() != physical_pages.len() {
            return Err(IommuError::InvalidPage);
        }
        // `installed_exactly` keeps one reach bit per page on the stack.
        if pages.len() > MAX_DMA_TABLE_PAGES {
            return Err(IommuError::TableFull);
        }
        for (index, address) in physical_pages.iter().copied().enumerate() {
            validate_table_page(address, physical_width)?;
            if physical_pages[..index].contains(&address) {
                return Err(IommuError::InvalidPage);
            }
        }
        for page in pages.iter_mut() {
            page.entries.fill(0);
        }
        Ok(Self {
            format,
            device,
            pages,
            physical_pages,
            used_pages: 1,
            physical_width,
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            pinned_for: None,
        })
    }

    #[cfg(test)]
    pub const fn device(&self) -> PciFunction {
        self.device
    }

    /// The hardware encoding these tables were built with. Backend
    /// validators must bind this to their backend: a VT-d context
    /// pointing at AMD-mode tables audits cleanly in AMD encoding
    /// but proves nothing about Intel translation, and vice versa.
    #[cfg(test)]
    pub const fn format(&self) -> DmaTableFormat {
        self.format
    }

    pub const fn root_address(&self) -> u64 {
        self.physical_pages[0]
    }

    /// Whether every page object of the set, used or not, is the
    /// frame its physical address names, per `oracle` (ADR-0169).
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    pub fn frames_identified(&self, oracle: &impl TableFrameOracle) -> bool {
        self.pages
            .iter()
            .zip(self.physical_pages)
            .all(|(page, &physical)| frame_identified(oracle, page, physical))
    }

    fn page_index(&self, address: u64) -> Result<usize, IommuError> {
        self.physical_pages[..self.used_pages]
            .iter()
            .position(|candidate| *candidate == address)
            .ok_or(IommuError::ForeignTable)
    }

    fn ensure_capacity(&self, count: usize) -> Result<(), IommuError> {
        if count > self.pages.len() - self.used_pages {
            return Err(IommuError::TableFull);
        }
        Ok(())
    }

    fn allocate_page(&mut self) -> usize {
        let index = self.used_pages;
        self.pages[index].entries.fill(0);
        self.used_pages += 1;
        index
    }

    fn indices(iova: u64) -> [usize; 4] {
        [39, 30, 21, 12].map(|shift| ((iova >> shift) & 0x1ff) as usize)
    }

    fn leaf_value(
        &self,
        device: PciFunction,
        iova: u64,
        physical: u64,
        permissions: DmaPermissions,
    ) -> Result<u64, IommuError> {
        device.validate()?;
        if device != self.device {
            return Err(IommuError::DeviceMismatch);
        }
        let flags = self.format.leaf_flags(permissions);
        if flags == 0 {
            return Err(IommuError::InvalidPermissions);
        }
        validate_table_page(iova, 48)?;
        validate_table_page(physical, self.physical_width)?;
        Ok(physical | flags)
    }

    fn next_table(&self, entry: u64, depth: usize) -> Result<Option<usize>, IommuError> {
        if entry == 0 {
            return Ok(None);
        }
        let address = entry & ADDRESS_MASK;
        if entry != self.format.directory(address, depth) {
            return Err(IommuError::CorruptTable);
        }
        self.page_index(address).map(Some)
    }

    /// Add one 4-KiB device mapping. The complete missing path is capacity
    /// checked before any entry is changed, so exhaustion leaves tables intact.
    pub fn map_page(
        &mut self,
        device: PciFunction,
        iova: u64,
        physical: u64,
        permissions: DmaPermissions,
    ) -> Result<(), IommuError> {
        let value = self.leaf_value(device, iova, physical, permissions)?;
        let indices = Self::indices(iova);
        let mut table_index = 0;
        let mut missing = 0;
        let mut first_missing = 4;
        for level in 0..3 {
            let entry = self.pages[table_index].entries[indices[level]];
            let Some(next) = self.next_table(entry, level)? else {
                first_missing = level;
                missing = 3 - level;
                break;
            };
            table_index = next;
        }

        if first_missing == 4 {
            let leaf = self.pages[table_index].entries[indices[3]];
            if self.format.leaf_present(leaf) {
                return Err(IommuError::EntryAlreadyPresent);
            }
            if leaf != 0 {
                return Err(IommuError::CorruptTable);
            }
        }
        self.ensure_capacity(missing)?;

        table_index = 0;
        for level in 0..3 {
            let entry = self.pages[table_index].entries[indices[level]];
            if entry != 0 {
                table_index = self.page_index(entry & ADDRESS_MASK)?;
                continue;
            }
            let next = self.allocate_page();
            let next_address = self.physical_pages[next];
            self.pages[table_index].entries[indices[level]] =
                self.format.directory(next_address, level);
            fence(Ordering::Release);
            table_index = next;
        }

        self.pages[table_index].entries[indices[3]] = value;
        fence(Ordering::Release);
        Ok(())
    }

    /// Clear only the expected 4-KiB leaf. The serialized caller must keep
    /// both the mapped frame and all paging structures pinned through the
    /// required hardware invalidation and verified device quiescence.
    pub fn unmap_page(
        &mut self,
        device: PciFunction,
        iova: u64,
        physical: u64,
        permissions: DmaPermissions,
    ) -> Result<(), IommuError> {
        let expected = self.leaf_value(device, iova, physical, permissions)?;
        let indices = Self::indices(iova);
        let mut table = 0;
        for (depth, index) in indices[..3].iter().enumerate() {
            table = self
                .next_table(self.pages[table].entries[*index], depth)?
                .ok_or(IommuError::MappingMismatch)?;
        }
        let leaf = &mut self.pages[table].entries[indices[3]];
        if *leaf != expected {
            return Err(IommuError::MappingMismatch);
        }
        *leaf = 0;
        fence(Ordering::Release);
        Ok(())
    }

    /// Apply one ledger request to these tables (ADR-0153): map every
    /// 4-KiB page of a publish, or clear every leaf of a revoke, then read
    /// the walk back. Only the result of this call lets a backend
    /// invalidation producer run, so the hardware is never told to flush
    /// before the page tables say what the ledger promised. A request for
    /// another device, another IOMMU family, an unaligned or empty range,
    /// or a revoke whose leaves are not all exactly the published ones is
    /// refused before any entry changes; a publish that runs out of table
    /// pages part way removes the leaves it already wrote.
    pub fn apply(&mut self, request: InvalidationRequest) -> Result<DmaTablesApplied, IommuError> {
        let requested = request.device();
        let device = PciFunction {
            segment: requested.segment,
            bus: requested.bus,
            device: requested.device,
            function: requested.function,
        };
        device.validate()?;
        if device != self.device {
            return Err(IommuError::DeviceMismatch);
        }
        let family_matches = match (self.format, request.family()) {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            (DmaTableFormat::VtdSecondLevel, IommuFamily::IntelVtd) => true,
            #[cfg(any(test, amdvi_unit))]
            (DmaTableFormat::AmdViMode4, IommuFamily::AmdVi) => true,
            _ => false,
        };
        if !family_matches {
            return Err(IommuError::ForeignTable);
        }
        let PolicyPermissions { device_read, device_write } = request.permissions();
        let permissions = DmaPermissions { device_read, device_write };
        let (iova, length) = request.range();
        let physical = request.physical_base();
        if length == 0 || length & (PAGE_SIZE - 1) != 0 {
            return Err(IommuError::InvalidPage);
        }
        if iova.checked_add(length).is_none() || physical.checked_add(length).is_none() {
            return Err(IommuError::InvalidPage);
        }
        let pages = length / PAGE_SIZE;
        let page = |index: u64| (iova + index * PAGE_SIZE, physical + index * PAGE_SIZE);
        match request.kind() {
            InvalidationKind::PublishMapping => {
                for index in 0..pages {
                    let (page_iova, page_physical) = page(index);
                    if let Err(error) = self.map_page(device, page_iova, page_physical, permissions) {
                        for done in 0..index {
                            let (done_iova, done_physical) = page(done);
                            // These leaves were written by this call and
                            // nothing else has run since, so they match.
                            let _ = self.unmap_page(device, done_iova, done_physical, permissions);
                        }
                        return Err(error);
                    }
                }
                if !(0..pages).all(|index| {
                    let (page_iova, page_physical) = page(index);
                    self.contains_mapping(device, page_iova, page_physical, permissions)
                }) {
                    return Err(IommuError::CorruptTable);
                }
            }
            InvalidationKind::RevokeMapping => {
                if !(0..pages).all(|index| {
                    let (page_iova, page_physical) = page(index);
                    self.contains_mapping(device, page_iova, page_physical, permissions)
                }) {
                    return Err(IommuError::MappingMismatch);
                }
                for index in 0..pages {
                    let (page_iova, page_physical) = page(index);
                    self.unmap_page(device, page_iova, page_physical, permissions)?;
                }
                if (0..pages).any(|index| {
                    let (page_iova, page_physical) = page(index);
                    self.contains_mapping(device, page_iova, page_physical, permissions)
                }) {
                    return Err(IommuError::CorruptTable);
                }
            }
        }
        Ok(DmaTablesApplied {
            request,
            root: self.root_address(),
            format: self.format,
        })
    }

    /// Audit readback: the complete walk for `iova` ends at exactly
    /// the leaf `map_page` would have written for this physical page
    /// and permissions. A missing path, corrupt directory entry, or
    /// differing leaf refuses.
    pub fn contains_mapping(
        &self,
        device: PciFunction,
        iova: u64,
        physical: u64,
        permissions: DmaPermissions,
    ) -> bool {
        let Ok(expected) = self.leaf_value(device, iova, physical, permissions) else {
            return false;
        };
        let indices = Self::indices(iova);
        let mut table = 0;
        for (depth, index) in indices[..3].iter().enumerate() {
            match self.next_table(self.pages[table].entries[*index], depth) {
                Ok(Some(next)) => table = next,
                _ => return false,
            }
        }
        self.pages[table].entries[indices[3]] == expected
    }

    /// Audit readback of the whole table set (ADR-0167). Every entry
    /// reachable from the root must be zero, a canonical directory
    /// entry to a page of this set that no other entry reaches, or a
    /// leaf equal to exactly the leaf [`Self::map_page`] writes for the
    /// claim at that IOVA; and every claim must be installed. Where
    /// [`Self::contains_mapping`] proves claimed ⊆ installed, this
    /// proves installed = claimed: an unclaimed leaf, a leaf with other
    /// bits or permissions, a subtree reached twice (which would map
    /// it at two IOVAs), a directory back to the root, or a page
    /// outside the set refuses. Claims must name distinct IOVAs.
    #[cfg(test)]
    pub fn installed_exactly(
        &self,
        device: PciFunction,
        claimed: &[(u64, u64, DmaPermissions)],
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device != self.device {
            return Err(IommuError::DeviceMismatch);
        }
        for &(iova, physical, permissions) in claimed {
            self.leaf_value(device, iova, physical, permissions)?;
        }
        let mut reached = [0_u64; MAX_DMA_TABLE_PAGES / 64];
        // The root is reached already: a directory back to it refuses.
        reached[0] = 1;
        let mut leaves = 0;
        self.audit_exact_level(0, 0, 0, claimed, &mut reached, &mut leaves)?;
        // Each counted leaf sits at its own IOVA and matched a claim
        // there, so the count equals the claims only when every claim
        // is installed and no two claims name one IOVA.
        if leaves != claimed.len() {
            return Err(IommuError::MappingMismatch);
        }
        Ok(())
    }

    #[cfg(test)]
    fn audit_exact_level(
        &self,
        table: usize,
        depth: usize,
        prefix: u64,
        claimed: &[(u64, u64, DmaPermissions)],
        reached: &mut [u64; MAX_DMA_TABLE_PAGES / 64],
        leaves: &mut usize,
    ) -> Result<(), IommuError> {
        let shift = 39 - 9 * depth as u32;
        for (index, &entry) in self.pages[table].entries.iter().enumerate() {
            if entry == 0 {
                continue;
            }
            let iova = prefix | ((index as u64) << shift);
            if depth == 3 {
                let &(_, physical, permissions) = claimed
                    .iter()
                    .find(|&&(candidate, _, _)| candidate == iova)
                    .ok_or(IommuError::MappingMismatch)?;
                if entry != self.leaf_value(self.device, iova, physical, permissions)? {
                    return Err(IommuError::MappingMismatch);
                }
                *leaves += 1;
                continue;
            }
            let next = self.next_table(entry, depth)?.ok_or(IommuError::CorruptTable)?;
            let (word, bit) = (next / 64, 1_u64 << (next % 64));
            if reached[word] & bit != 0 {
                return Err(IommuError::CorruptTable);
            }
            reached[word] |= bit;
            self.audit_exact_level(next, depth + 1, iova, claimed, reached, leaves)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn translate_for_test(
        &self,
        device: PciFunction,
        iova: u64,
        access: DmaAccess,
    ) -> Result<Option<u64>, IommuError> {
        self.translate(device, iova, access)
    }

    /// Walk the tables as the unit would: the physical address `device`
    /// reaches at `iova` with `access`, or None where it would fault.
    #[cfg(any(test, vtd_driver_proof, amdvi_driver_proof))]
    pub fn translate(
        &self,
        device: PciFunction,
        iova: u64,
        access: DmaAccess,
    ) -> Result<Option<u64>, IommuError> {
        device.validate()?;
        if device != self.device {
            return Err(IommuError::DeviceMismatch);
        }
        if iova >= (1_u64 << 48) {
            return Ok(None);
        }
        let indices = Self::indices(iova);
        let mut table_index = 0;
        for (depth, index) in indices[..3].iter().enumerate() {
            let entry = self.pages[table_index].entries[*index];
            let Some(next) = self.next_table(entry, depth)? else {
                return Ok(None);
            };
            table_index = next;
        }
        let leaf = self.pages[table_index].entries[indices[3]];
        if !self.format.leaf_present(leaf) {
            return Ok(None);
        }
        let allowed = self.format.leaf_allows(leaf, access);
        Ok(allowed.then_some((leaf & ADDRESS_MASK) | (iova & (PAGE_SIZE - 1))))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", amdvi_unit, vtd_driver_proof))]
pub enum DmaAccess {
    DeviceRead,
    DeviceWrite,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acpi_backend_selection_requires_an_unambiguous_family_with_units() {
        use FirmwareIommuBackend::*;

        for (dmar, ivrs, expected) in [
            (None, None, Unavailable),
            (Some(0), None, Unavailable),
            (None, Some(0), Unavailable),
            (Some(1), None, IntelVtd),
            (None, Some(2), AmdVi),
            (Some(1), Some(1), Ambiguous),
            (Some(1), Some(0), Ambiguous),
            (Some(0), Some(1), Ambiguous),
            (Some(0), Some(0), Ambiguous),
        ] {
            assert_eq!(FirmwareIommuBackend::from_acpi(dmar, ivrs), expected);
        }
    }

    #[test]
    fn detection_reports_the_backend_and_counts_the_qemu_smokes_read() {
        use FirmwareIommuBackend::*;
        assert_eq!(
            [Unavailable, IntelVtd, AmdVi, Ambiguous].map(FirmwareIommuBackend::name),
            ["unavailable", "intel_vtd", "amd_vi", "ambiguous"]
        );
        let mut amd = IommuDetection::new(AmdVi, 3);
        amd.record_verified(true);
        amd.record_verified(false);
        amd.record_rejected();
        assert_eq!(
            (amd.backend(), amd.declared(), amd.verified(), amd.rejected(), amd.firmware_enabled()),
            (AmdVi, 3, 2, 1, 1)
        );
    }

    #[test]
    fn boot_detection_is_ready_only_when_every_declared_unit_verifies() {
        use FirmwareIommuBackend::*;

        let mut vtd = IommuDetection::new(IntelVtd, 2);
        assert!(vtd.should_probe());
        vtd.record_verified(false);
        assert!(!vtd.ready());
        assert_eq!(vtd.reason(), "unit_unprobed");
        vtd.record_verified(true);
        assert!(vtd.ready());
        assert_eq!(vtd.reason(), "ok");
        assert_eq!(vtd.firmware_enabled(), 1);

        let mut amd = IommuDetection::new(AmdVi, 2);
        amd.record_verified(false);
        amd.record_rejected();
        assert!(!amd.ready());
        assert_eq!(amd.reason(), "unit_rejected");

        for (backend, declared, reason) in [
            (Unavailable, 0, "no_iommu_units"),
            (Ambiguous, 2, "ambiguous_firmware"),
            (IntelVtd, 0, "no_units"),
            (AmdVi, MAX_DETECTED_IOMMU_UNITS + 1, "too_many_units"),
        ] {
            let mut detection = IommuDetection::new(backend, declared);
            assert!(!detection.should_probe());
            for _ in 0..declared {
                detection.record_verified(false);
            }
            assert!(!detection.ready(), "{backend:?} {declared}");
            assert_eq!(detection.reason(), reason);
        }
    }

    #[test]
    fn declared_units_merge_ivrs_repeats_but_flag_dmar_repeats() {
        let unit = |base| DeclaredUnit {
            segment: 0,
            register_base: base,
            physical_address_width: 48,
        };
        let mut ivrs = DeclaredUnits::ivrs();
        ivrs.push(unit(0xfed8_0000));
        ivrs.push(unit(0xfed8_0000));
        ivrs.push(DeclaredUnit {
            segment: 1,
            ..unit(0xfed8_0000)
        });
        assert_eq!(ivrs.declared(), 2);
        assert_eq!(ivrs.conflicting_repeats(), 0);
        assert_eq!(ivrs.iter().count(), 2);

        let mut dmar = DeclaredUnits::dmar();
        dmar.push(unit(0xfed9_0000));
        dmar.push(unit(0xfed9_0000));
        assert_eq!(dmar.declared(), 1);
        assert_eq!(dmar.conflicting_repeats(), 1);

        let mut many = DeclaredUnits::dmar();
        for index in 0..=MAX_DETECTED_IOMMU_UNITS as u64 {
            many.push(unit(0x1_0000_0000 + index * 0x1000));
        }
        assert_eq!(many.declared(), MAX_DETECTED_IOMMU_UNITS + 1);
        assert_eq!(many.iter().count(), MAX_DETECTED_IOMMU_UNITS);
        assert!(
            !IommuDetection::new(FirmwareIommuBackend::IntelVtd, many.declared()).should_probe()
        );
    }

    #[test]
    fn amd_vi_boot_snapshot_decodes_walk_depth_and_firmware_state() {
        // QEMU 8.2 advertises HATS=2 (six levels) and boots with IommuEn off.
        let qemu_efr = (2 << 10) | (2 << 12) | 0x1d3;
        let state = AmdViUnitState::from_snapshot(0xfed8_0000, 48, 0, qemu_efr, 0, 0x8).unwrap();
        assert_eq!(state.host_translation_levels, 6);
        assert!(!state.firmware_enabled);
        assert!(!state.event_log_enabled);
        assert_eq!(state.extended_features, qemu_efr);

        let enabled = AmdViUnitState::from_snapshot(0xfed8_0000, 48, 1, 0, 0x1001, 0).unwrap();
        assert_eq!(enabled.host_translation_levels, 4);
        assert!(enabled.firmware_enabled);
        assert!(!enabled.event_log_enabled);
        assert_eq!(enabled.segment, 1);

        // CONTROL bits 0+2: unit and event log both currently on.
        let event_log_on =
            AmdViUnitState::from_snapshot(0xfed8_0000, 48, 1, 0, 0x5, 0).unwrap();
        assert!(event_log_on.firmware_enabled);
        assert!(event_log_on.event_log_enabled);

        // Event-log-only (bit 2): the fields decode independently.
        let event_only =
            AmdViUnitState::from_snapshot(0xfed8_0000, 48, 1, 0, 0x4, 0).unwrap();
        assert!(!event_only.firmware_enabled);
        assert!(event_only.event_log_enabled);

        assert_eq!(
            AmdViUnitState::from_snapshot(0xfed8_0000, 48, 0, 3 << 10, 0, 0),
            Err(IommuError::UnsupportedGuestWidth)
        );
        for (efr, control, status) in [(u64::MAX, 0, 0), (0, u64::MAX, 0), (0, 0, u64::MAX)] {
            assert_eq!(
                AmdViUnitState::from_snapshot(0xfed8_0000, 48, 0, efr, control, status),
                Err(IommuError::UnresponsiveRegisters)
            );
        }
        assert_eq!(
            AmdViUnitState::from_snapshot(0xfed8_0800, 48, 0, 0, 0, 0),
            Err(IommuError::InvalidRegisterBase)
        );
        assert_eq!(
            AmdViUnitState::from_snapshot(1 << 40, 40, 0, 0, 0, 0),
            Err(IommuError::InvalidRegisterBase)
        );
    }

    #[test]
    fn vtd_unit_state_decodes_gsts_present_state_and_refuses_dead_registers() {
        let off = VtdUnitState::from_snapshot(0xfed9_0000, 48, 2, 0).unwrap();
        assert_eq!(off.register_base, 0xfed9_0000);
        assert_eq!(off.segment, 2);
        assert!(!off.translation_enabled);
        assert!(!off.root_table_set);

        // Literal bits lock the constant values themselves
        // (TE = bit 31, RTPS = bit 30), independent of the consts.
        let on = VtdUnitState::from_snapshot(0xfed9_0000, 48, 2, 0xC000_0000).unwrap();
        assert!(on.translation_enabled);
        assert!(on.root_table_set);

        // TE-only: each bit decodes independently.
        let te_only = VtdUnitState::from_snapshot(0xfed9_0000, 48, 2, 0x8000_0000).unwrap();
        assert!(te_only.translation_enabled);
        assert!(!te_only.root_table_set);

        // Each bit decodes independently; other GSTS bits are ignored.
        let root_only =
            VtdUnitState::from_snapshot(0xfed9_0000, 48, 2, 0x4000_0001).unwrap();
        assert!(!root_only.translation_enabled);
        assert!(root_only.root_table_set);

        assert_eq!(
            VtdUnitState::from_snapshot(0xfed9_0000, 48, 2, u32::MAX),
            Err(IommuError::UnresponsiveRegisters)
        );
        assert_eq!(
            VtdUnitState::from_snapshot(0xfed9_0800, 48, 2, 0),
            Err(IommuError::InvalidRegisterBase)
        );
        assert_eq!(
            VtdUnitState::from_snapshot(1 << 40, 40, 2, 0),
            Err(IommuError::InvalidRegisterBase)
        );
    }

    #[test]
    fn os_enablement_counts_only_observed_transitions() {
        let vtd = |segment, register_base, on| VtdUnitState {
            register_base,
            segment,
            translation_enabled: on,
            root_table_set: on,
        };
        // Firmware-on unit does not count; the OS transition does.
        let before = [vtd(0, 0x1000, false), vtd(1, 0x2000, true)];
        let after = [vtd(0, 0x1000, true), vtd(1, 0x2000, true)];
        assert_eq!(count_vtd_os_enabled(&before, &after), Ok((1, 2)));
        assert_eq!(count_vtd_os_enabled(&before, &before), Ok((0, 2)));
        // Reverse transition fails closed.
        assert_eq!(
            count_vtd_os_enabled(&after, &before),
            Err(IommuError::DeviceMismatch)
        );
        // Unpaired unit fails closed.
        let mut unpaired = after;
        unpaired[1] = vtd(2, 0x3000, true);
        assert_eq!(
            count_vtd_os_enabled(&before, &unpaired),
            Err(IommuError::DeviceMismatch)
        );
        // Duplicate keys fail closed.
        let dup = [vtd(0, 0x1000, false), vtd(0, 0x1000, true)];
        assert_eq!(
            count_vtd_os_enabled(&dup, &dup),
            Err(IommuError::DeviceMismatch)
        );
        // Empty snapshot sets refuse: no declared units, no proof.
        assert_eq!(
            count_vtd_os_enabled(&[], &[]),
            Err(IommuError::DeviceMismatch)
        );
        // Discriminating duplicate fixture: without the duplicate
        // guard this pair would count (2, 2).
        let dup_before = [vtd(0, 0x1000, false), vtd(0, 0x1000, false)];
        let dup_after = [vtd(0, 0x1000, true), vtd(0, 0x1000, true)];
        assert_eq!(
            count_vtd_os_enabled(&dup_before, &dup_after),
            Err(IommuError::DeviceMismatch)
        );
        // After-only duplicate key fails closed explicitly.
        let distinct_before = [vtd(0, 0x1000, false), vtd(1, 0x2000, false)];
        assert_eq!(
            count_vtd_os_enabled(&distinct_before, &dup_after),
            Err(IommuError::DeviceMismatch)
        );
        // Length mismatch fails closed.
        assert_eq!(
            count_vtd_os_enabled(&distinct_before[..1], &after),
            Err(IommuError::DeviceMismatch)
        );
        // Pairing keys are conjunctive: segment alone and base
        // alone each discriminate.
        let seg_before = [vtd(0, 0x1000, false), vtd(1, 0x1000, false)];
        let seg_after = [vtd(0, 0x1000, true), vtd(1, 0x1000, false)];
        assert_eq!(count_vtd_os_enabled(&seg_before, &seg_after), Ok((1, 2)));
        let base_before = [vtd(0, 0x1000, false), vtd(0, 0x2000, false)];
        let base_after = [vtd(0, 0x1000, false), vtd(0, 0x2000, true)];
        assert_eq!(count_vtd_os_enabled(&base_before, &base_after), Ok((1, 2)));
        // RTPS is not the counted field (a field swap would count
        // 0 here), and RTPS regression fails closed.
        let rtps_before = [VtdUnitState {
            register_base: 0x1000,
            segment: 0,
            translation_enabled: false,
            root_table_set: true,
        }];
        let rtps_after = [VtdUnitState {
            register_base: 0x1000,
            segment: 0,
            translation_enabled: true,
            root_table_set: true,
        }];
        assert_eq!(count_vtd_os_enabled(&rtps_before, &rtps_after), Ok((1, 1)));
        let rtps_regressed = [VtdUnitState {
            register_base: 0x1000,
            segment: 0,
            translation_enabled: true,
            root_table_set: false,
        }];
        assert_eq!(
            count_vtd_os_enabled(&rtps_before, &rtps_regressed),
            Err(IommuError::DeviceMismatch)
        );

        let amd = |segment, register_base, on| AmdViUnitState {
            register_base,
            segment,
            extended_features: 0,
            host_translation_levels: 4,
            firmware_enabled: on,
            event_log_enabled: false,
        };
        let before = [amd(0, 0x1000, false), amd(1, 0x2000, true)];
        let after = [amd(0, 0x1000, true), amd(1, 0x2000, true)];
        assert_eq!(count_amdvi_os_enabled(&before, &after), Ok((1, 2)));
        assert_eq!(
            count_amdvi_os_enabled(&after, &before),
            Err(IommuError::DeviceMismatch)
        );
        // AMD mirror guards: empty, duplicate, length, drift.
        assert_eq!(
            count_amdvi_os_enabled(&[], &[]),
            Err(IommuError::DeviceMismatch)
        );
        let amd_dup_before = [amd(0, 0x1000, false), amd(0, 0x1000, false)];
        let amd_dup_after = [amd(0, 0x1000, true), amd(0, 0x1000, true)];
        assert_eq!(
            count_amdvi_os_enabled(&amd_dup_before, &amd_dup_after),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(
            count_amdvi_os_enabled(&before[..1], &after),
            Err(IommuError::DeviceMismatch)
        );
        let mut drifted = after[0];
        drifted.extended_features = 1;
        assert_eq!(
            count_amdvi_os_enabled(&before[..1], &[drifted]),
            Err(IommuError::DeviceMismatch)
        );
        // No transition: declared only, token validation refuses.
        assert_eq!(count_amdvi_os_enabled(&before[..1], &before[..1]), Ok((0, 1)));
    }

    /// Fake unit modelling the hardware side of the runtime enable
    /// operations: a GCMD TE write (or CONTROL IommuEn write) takes
    /// effect after a configurable number of status reads, or never
    /// when the delay is `None`. CONTROL bits other than IommuEn
    /// read back as written immediately; IommuEn reads back only
    /// once the delay elapses.
    struct FakeUnitRegisters {
        base: u64,
        gsts: u32,
        gcmd_writes: usize,
        gcmd_last: u32,
        gsts_reads: usize,
        te_delay: Option<usize>,
        te_pending: Option<usize>,
        clear_rtps_on_te: bool,
        te_reads_until_clear: Option<usize>,
        te_clear_countdown: Option<usize>,
        control: u64,
        status: u64,
        efr: u64,
        control_writes: usize,
        control_last: u64,
        en_delay: Option<usize>,
        en_pending: Option<usize>,
        efr_after_write: Option<u64>,
        drop_control_bits: u64,
        control_reads: usize,
        control_clear_after_reads: Option<(usize, u64)>,
        gsts_mutation: Option<(usize, u32)>,
        base_registers: [u64; 3],
        heads: [u64; 4],
        control_mutation: Option<(usize, u64)>,
        corrupt_base_readback: bool,
        accesses: usize,
        rtaddr: u64,
        rtaddr_xor: u64,
        srtp_completes: bool,
        ccmd: u64,
        ccmd_stuck: bool,
    }

    impl FakeUnitRegisters {
        fn vtd(base: u64, gsts: u32, te_delay: Option<usize>) -> Self {
            Self {
                base,
                gsts,
                gcmd_writes: 0,
                gcmd_last: 0,
                gsts_reads: 0,
                te_delay,
                te_pending: None,
                clear_rtps_on_te: false,
                te_reads_until_clear: None,
                te_clear_countdown: None,
                control: 0,
                status: 0,
                efr: 0,
                control_writes: 0,
                control_last: 0,
                en_delay: None,
                en_pending: None,
                efr_after_write: None,
                drop_control_bits: 0,
                control_reads: 0,
                control_clear_after_reads: None,
                gsts_mutation: None,
                base_registers: [0; 3],
                heads: [0; 4],
                control_mutation: None,
                corrupt_base_readback: false,
                accesses: 0,
                rtaddr: 0,
                rtaddr_xor: 0,
                srtp_completes: true,
                ccmd: 0,
                ccmd_stuck: false,
            }
        }

        fn amdvi(base: u64, control: u64, en_delay: Option<usize>) -> Self {
            Self {
                base,
                gsts: 0,
                gcmd_writes: 0,
                gcmd_last: 0,
                gsts_reads: 0,
                te_delay: None,
                te_pending: None,
                clear_rtps_on_te: false,
                te_reads_until_clear: None,
                te_clear_countdown: None,
                control,
                status: 0,
                efr: 0,
                control_writes: 0,
                control_last: 0,
                en_delay,
                en_pending: None,
                efr_after_write: None,
                drop_control_bits: 0,
                control_reads: 0,
                control_clear_after_reads: None,
                gsts_mutation: None,
                base_registers: [0; 3],
                heads: [0; 4],
                control_mutation: None,
                corrupt_base_readback: false,
                accesses: 0,
                rtaddr: 0,
                rtaddr_xor: 0,
                srtp_completes: true,
                ccmd: 0,
                ccmd_stuck: false,
            }
        }

        fn base_read(&self, index: usize) -> u64 {
            let value = self.base_registers[index];
            if self.corrupt_base_readback {
                value ^ 1
            } else {
                value
            }
        }
    }

    impl IommuUnitRegisters for FakeUnitRegisters {
        fn register_base(&self) -> u64 {
            self.base
        }

        fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
            self.accesses += 1;
            match offset {
                VTD_REG_GSTS => {
                    self.gsts_reads += 1;
                    if let Some(remaining) = self.te_pending {
                        if remaining == 0 {
                            self.gsts |= VTD_GSTS_TRANSLATION_ENABLED;
                            if self.clear_rtps_on_te {
                                self.gsts &= !VTD_GSTS_ROOT_TABLE_SET;
                            }
                            self.te_pending = None;
                            self.te_clear_countdown = self.te_reads_until_clear;
                        } else {
                            self.te_pending = Some(remaining - 1);
                        }
                    } else if let Some(countdown) = self.te_clear_countdown {
                        if countdown == 0 {
                            self.gsts &= !VTD_GSTS_TRANSLATION_ENABLED;
                            self.te_clear_countdown = None;
                        } else {
                            self.te_clear_countdown = Some(countdown - 1);
                        }
                    }
                    let result = self.gsts;
                    // Optional scripted mutation landing after the
                    // Nth GSTS read returns: models state changing
                    // between a producer's phases.
                    if let Some((after_reads, value)) = self.gsts_mutation {
                        if self.gsts_reads == after_reads {
                            self.gsts = value;
                        }
                    }
                    Ok(result)
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
            self.accesses += 1;
            match offset {
                VTD_REG_GCMD => {
                    self.gcmd_writes += 1;
                    self.gcmd_last = value;
                    if value & VTD_GCMD_TRANSLATION_ENABLE != 0 {
                        self.te_pending = self.te_delay;
                    }
                    if value & VTD_GCMD_SET_ROOT_TABLE != 0 && self.srtp_completes {
                        self.gsts |= VTD_GSTS_ROOT_TABLE_SET;
                    }
                    Ok(())
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
            self.accesses += 1;
            match offset {
                AMDVI_REG_DEVICE_TABLE_BASE => Ok(self.base_read(0)),
                AMDVI_REG_COMMAND_BUFFER_BASE => Ok(self.base_read(1)),
                AMDVI_REG_EVENT_LOG_BASE => Ok(self.base_read(2)),
                AMDVI_REG_COMMAND_BUFFER_HEAD => Ok(self.heads[0]),
                AMDVI_REG_COMMAND_BUFFER_TAIL => Ok(self.heads[1]),
                AMDVI_REG_EVENT_LOG_HEAD => Ok(self.heads[2]),
                AMDVI_REG_EVENT_LOG_TAIL => Ok(self.heads[3]),
                AMDVI_REG_CONTROL => {
                    self.control_reads += 1;
                    if let Some(remaining) = self.en_pending {
                        if remaining == 0 {
                            self.control |= AMDVI_CONTROL_IOMMU_ENABLE;
                        } else {
                            self.en_pending = Some(remaining - 1);
                        }
                    }
                    // Optional scripted clear landing after the Nth
                    // CONTROL read: models bits dropping between a
                    // producer's poll and its final sweep.
                    if let Some((after_reads, bits)) = self.control_clear_after_reads {
                        if self.control_reads > after_reads {
                            self.control &= !bits;
                        }
                    }
                    let result = self.control;
                    // Optional scripted mutation landing after the
                    // Nth CONTROL read returns: models the unit
                    // changing state between producer phases.
                    if let Some((after_reads, value)) = self.control_mutation {
                        if self.control_reads == after_reads {
                            self.control = value;
                        }
                    }
                    Ok(result)
                }
                AMDVI_REG_EXTENDED_FEATURES => Ok(self.efr),
                AMDVI_REG_STATUS => Ok(self.status),
                VTD_REG_RTADDR => Ok(self.rtaddr ^ self.rtaddr_xor),
                VTD_REG_CCMD => Ok(self.ccmd),
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
            self.accesses += 1;
            match offset {
                AMDVI_REG_DEVICE_TABLE_BASE => {
                    self.base_registers[0] = value;
                    Ok(())
                }
                AMDVI_REG_COMMAND_BUFFER_BASE => {
                    self.base_registers[1] = value;
                    Ok(())
                }
                AMDVI_REG_EVENT_LOG_BASE => {
                    self.base_registers[2] = value;
                    Ok(())
                }
                VTD_REG_RTADDR => {
                    self.rtaddr = value;
                    Ok(())
                }
                VTD_REG_CCMD => {
                    self.ccmd = if self.ccmd_stuck { value } else { value & !VTD_CCMD_INVALIDATE };
                    Ok(())
                }
                AMDVI_REG_CONTROL => {
                    self.control_writes += 1;
                    self.control_last = value;
                    self.control = value & !AMDVI_CONTROL_IOMMU_ENABLE & !self.drop_control_bits;
                    if let Some(efr) = self.efr_after_write {
                        self.efr = efr;
                    }
                    if value & AMDVI_CONTROL_IOMMU_ENABLE != 0 {
                        self.en_pending = self.en_delay;
                    }
                    Ok(())
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }
    }

    fn declared_vtd(base: u64) -> DeclaredUnit {
        DeclaredUnit {
            segment: 0,
            register_base: base,
            physical_address_width: 48,
        }
    }

    fn declared_amdvi(base: u64) -> DeclaredUnit {
        DeclaredUnit {
            segment: 1,
            register_base: base,
            physical_address_width: 48,
        }
    }

    /// AMD-Vi ownership/publication state is process-global and the
    /// test harness runs tests on parallel threads: every test that
    /// claims a unit holds this guard (declared first, so it drops
    /// last) and starts from a reset table. The reset is test-only;
    /// production slots are never freed.
    pub(super) fn amdvi_state_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        AMDVI_OWNERSHIP.reset();
        VTD_OWNERSHIP.reset();
        guard
    }

    /// Claim `unit` and publish quiescent test bases on `fake`.
    fn owned_published(
        fake: &mut FakeUnitRegisters,
        unit: DeclaredUnit,
    ) -> (AmdViUnitOwner, AmdViBasesVerified) {
        let mut owner = claim_amdvi_unit(unit).unwrap();
        let token =
            publish_and_verify_amdvi_bases(&mut owner, fake, unit, 0x1000, 0x2000, 0x3000)
                .unwrap();
        (owner, token)
    }

    #[test]
    fn runtime_vtd_enable_transitions_and_counts_complete_coverage() {
        let unit = declared_vtd(0xfed9_0000);
        let mut declared = DeclaredUnits::dmar();
        declared.push(unit);
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(2));
        let token = enable_vtd_units_os(&mut [&mut fake], &declared, 8).unwrap();
        assert_eq!((token.enabled(), token.declared()), (1, 1));
        assert_eq!(fake.gcmd_writes, 1);
        assert_eq!(fake.gcmd_last, VTD_GCMD_TRANSLATION_ENABLE);

        // The single-unit operation returns the verified snapshot.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, VTD_GSTS_ROOT_TABLE_SET, Some(0));
        let after = enable_vtd_unit_os(&mut fake, unit, 8).unwrap();
        assert!(after.translation_enabled && after.root_table_set);
    }

    #[test]
    fn runtime_vtd_enable_refuses_without_writing() {
        let unit = declared_vtd(0xfed9_0000);

        // Firmware-pre-enabled: never counted as an OS transition.
        let mut fake = FakeUnitRegisters::vtd(
            0xfed9_0000,
            VTD_GSTS_TRANSLATION_ENABLED,
            Some(0),
        );
        assert_eq!(
            enable_vtd_unit_os(&mut fake, unit, 8),
            Err(IommuError::UnitAlreadyEnabled)
        );
        assert_eq!(fake.gcmd_writes, 0);

        // Accessor bound to a different aperture than declared.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        assert_eq!(
            enable_vtd_unit_os(&mut fake, declared_vtd(0xfed9_1000), 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.gcmd_writes, 0);

        // All-ones GSTS: nothing decoded the aperture.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, u32::MAX, Some(0));
        assert_eq!(
            enable_vtd_unit_os(&mut fake, unit, 8),
            Err(IommuError::UnresponsiveRegisters)
        );
        assert_eq!(fake.gcmd_writes, 0);

        // Zero budget fails before any access.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        assert_eq!(
            enable_vtd_unit_os(&mut fake, unit, 0),
            Err(IommuError::InvalidPollBudget)
        );
        assert_eq!(fake.gcmd_writes, 0);
        assert_eq!(fake.gsts_reads, 0);
    }

    #[test]
    fn runtime_vtd_enable_timeout_is_bounded_and_rtps_regression_fails() {
        let unit = declared_vtd(0xfed9_0000);

        // Enable never takes effect: exactly the before-read plus
        // the bounded polls happen, then EnableTimeout.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, None);
        assert_eq!(
            enable_vtd_unit_os(&mut fake, unit, 4),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(fake.gcmd_writes, 1);
        assert_eq!(fake.gsts_reads, 5);

        // RTPS set before the enable must still read set after it.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, VTD_GSTS_ROOT_TABLE_SET, Some(0));
        fake.clear_rtps_on_te = true;
        assert_eq!(
            enable_vtd_unit_os(&mut fake, unit, 8),
            Err(IommuError::DeviceMismatch)
        );
    }

    #[test]
    fn runtime_vtd_enable_units_preflight_blocks_all_writes() {
        let units = [
            declared_vtd(0xfed9_0000),
            DeclaredUnit {
                segment: 1,
                register_base: 0xfed9_1000,
                physical_address_width: 48,
            },
        ];
        // Declared set sourced from the ACPI DeclaredUnits list.
        let mut declared = DeclaredUnits::dmar();
        for unit in units {
            declared.push(unit);
        }
        assert!(declared.iter().eq(units.iter().copied()));

        // Second unit firmware-enabled: the whole set refuses in
        // preflight, before the first unit is written.
        let mut first = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let mut second = FakeUnitRegisters::vtd(
            0xfed9_1000,
            VTD_GSTS_TRANSLATION_ENABLED,
            Some(0),
        );
        assert_eq!(
            enable_vtd_units_os(&mut [&mut first, &mut second], &declared, 8),
            Err(IommuError::UnitAlreadyEnabled)
        );
        assert_eq!(first.gcmd_writes, 0);
        assert_eq!(second.gcmd_writes, 0);

        // Both disabled: complete coverage transitions and counts.
        let mut first = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let mut second = FakeUnitRegisters::vtd(0xfed9_1000, 0, Some(1));
        let token =
            enable_vtd_units_os(&mut [&mut first, &mut second], &declared, 8).unwrap();
        assert_eq!((token.enabled(), token.declared()), (2, 2));
    }

    #[test]
    fn runtime_enable_units_rejects_bad_declared_sets() {
        let unit = declared_vtd(0xfed9_0000);
        let other = declared_vtd(0xfed9_1000);
        let mut first = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let second = FakeUnitRegisters::vtd(0xfed9_1000, 0, Some(0));

        // Empty declared set.
        assert_eq!(
            enable_vtd_units_os(&mut [&mut first], &DeclaredUnits::dmar(), 8),
            Err(IommuError::DeviceMismatch)
        );
        // Accessor count does not cover the declared set.
        let mut two = DeclaredUnits::dmar();
        two.push(unit);
        two.push(other);
        assert_eq!(
            enable_vtd_units_os(&mut [&mut first], &two, 8),
            Err(IommuError::DeviceMismatch)
        );
        // DMAR conflicting repeats: detection not-ready, refused
        // before any snapshot or write.
        let mut conflicted = DeclaredUnits::dmar();
        conflicted.push(unit);
        conflicted.push(unit);
        assert_eq!(conflicted.conflicting_repeats(), 1);
        assert_eq!(
            enable_vtd_units_os(&mut [&mut first], &conflicted, 8),
            Err(IommuError::DeviceMismatch)
        );
        // Same aperture declared for two segments: segment is a
        // firmware claim, base identifies the unit — one physical
        // unit must never be counted twice.
        let mut aliased = DeclaredUnits::dmar();
        aliased.push(unit);
        aliased.push(DeclaredUnit { segment: 1, ..unit });
        let mut alias_first = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let mut alias_second = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        assert_eq!(
            enable_vtd_units_os(&mut [&mut alias_first, &mut alias_second], &aliased, 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(alias_first.gcmd_writes, 0);
        assert_eq!(alias_second.gcmd_writes, 0);
        assert_eq!(first.gcmd_writes, 0);
        assert_eq!(second.gcmd_writes, 0);

        // AMD mirror: empty set, same-aperture alias.
        let amd = declared_amdvi(0xfed8_0000);
        let mut amd_first = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let mut amd_second = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        assert_eq!(
            enable_amdvi_units_os(&mut [&mut amd_first], &mut [], &[], &DeclaredUnits::ivrs(), 0, 8),
            Err(IommuError::DeviceMismatch)
        );
        let mut amd_aliased = DeclaredUnits::ivrs();
        amd_aliased.push(amd);
        amd_aliased.push(DeclaredUnit { segment: 9, ..amd });
        assert_eq!(
            enable_amdvi_units_os(
                &mut [&mut amd_first, &mut amd_second],
                &mut [],
                &[],
                &amd_aliased,
                0,
                8
            ),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(amd_first.control_writes, 0);
        assert_eq!(amd_second.control_writes, 0);
    }

    #[test]
    fn runtime_amdvi_enable_preserves_control_bits_and_counts() {
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);

        // EventLogEn live before the enable (raised after a
        // quiescent publish) must survive the write; only IommuEn
        // is added by this operation.
        let mut declared = DeclaredUnits::ivrs();
        declared.push(unit);
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(1));
        let (mut owner, bases) = owned_published(&mut fake, unit);
        fake.control = AMDVI_CONTROL_EVENT_LOG_ENABLE;
        let token =
            enable_amdvi_units_os(&mut [&mut fake], &mut [&mut owner], &[bases], &declared, 0, 8)
                .unwrap();
        assert_eq!((token.enabled(), token.declared()), (1, 1));
        assert_eq!(fake.control_writes, 1);
        assert_eq!(
            fake.control_last,
            AMDVI_CONTROL_EVENT_LOG_ENABLE | AMDVI_CONTROL_IOMMU_ENABLE
        );

        // Caller extra enable bits ride the same write.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let bases =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000)
                .unwrap();
        let token = enable_amdvi_units_os(
            &mut [&mut fake],
            &mut [&mut owner],
            &[bases],
            &declared,
            1 << 12,
            8,
        )
        .unwrap();
        assert_eq!((token.enabled(), token.declared()), (1, 1));
        assert_eq!(fake.control_last, (1 << 12) | AMDVI_CONTROL_IOMMU_ENABLE);

        // Single-unit operation returns the verified snapshot, with
        // the pre-existing event-log bit still decoding as set.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, AMDVI_CONTROL_EVENT_LOG_ENABLE, Some(0));
        let after = enable_amdvi_unit_os(&mut fake, unit, 0, 8).unwrap();
        assert!(after.firmware_enabled && after.event_log_enabled);
    }

    #[test]
    fn runtime_amdvi_enable_refuses_without_writing() {
        let unit = declared_amdvi(0xfed8_0000);

        // Firmware-pre-enabled.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, AMDVI_CONTROL_IOMMU_ENABLE, Some(0));
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, unit, 0, 8),
            Err(IommuError::UnitAlreadyEnabled)
        );
        assert_eq!(fake.control_writes, 0);

        // Accessor bound to a different aperture than declared.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, declared_amdvi(0xfed8_1000), 0, 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.control_writes, 0);

        // Zero budget fails before any access.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, unit, 0, 0),
            Err(IommuError::InvalidPollBudget)
        );
        assert_eq!(fake.control_writes, 0);
        assert_eq!(fake.control_reads, 0);

        // Bits outside the allowlist refuse before any access.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, unit, 1 << 63, 8),
            Err(IommuError::InvalidControlBits)
        );
        assert_eq!(fake.control_writes, 0);
    }

    #[test]
    fn runtime_amdvi_bases_verified_token_gates_enable() {
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);
        let mut owner = claim_amdvi_unit(unit).unwrap();

        // Publish + readback mints the sealed token; the gated
        // enable then proceeds exactly like the unguarded op.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let verified =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let after =
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, verified).unwrap();
        assert!(after.firmware_enabled);
        assert_eq!(fake.control_writes, 1);

        // Corrupted readback during publish: no token is minted
        // and no CONTROL write has happened (the publish
        // snapshot reads CONTROL once).
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.corrupt_base_readback = true;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::BasesVerificationFailed)
        );
        // The publish snapshot read CONTROL once (quiescence
        // check); no CONTROL write may have happened.
        assert_eq!(fake.control_reads, 1);
        assert_eq!(fake.control_writes, 0);

        // Bases changed after minting: the gated enable refuses
        // before any CONTROL access. The device-table re-read
        // matches; the command-buffer re-read mismatches and
        // short-circuits before the event-log re-read.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let verified =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        fake.base_registers[1] = 0x9000;
        let accesses_before = fake.accesses;
        let control_reads_before = fake.control_reads;
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, verified),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_reads, control_reads_before);
        assert_eq!(fake.control_writes, 0);
        assert_eq!(fake.accesses, accesses_before + 2);

        // First-base mismatch short-circuits after a single
        // re-read; invalid arguments refuse before any access.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let verified =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let accesses_before = fake.accesses;
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 0, verified),
            Err(IommuError::InvalidPollBudget)
        );
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 1 << 63, 8, verified),
            Err(IommuError::InvalidControlBits)
        );
        assert_eq!(fake.accesses, accesses_before);
        fake.base_registers[0] = 0x9000;
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, verified),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.accesses, accesses_before + 1);
        assert_eq!(fake.control_writes, 0);

        // A token minted for this aperture does not transfer to a
        // different declared unit: identity refuses before any
        // register read, still with zero CONTROL writes.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let verified =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let control_reads_before = fake.control_reads;
        let accesses_before = fake.accesses;
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(
                &mut owner,
                &mut fake,
                declared_amdvi(0xfed8_1000),
                0,
                8,
                verified,
            ),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.control_reads, control_reads_before);
        assert_eq!(fake.accesses, accesses_before);
        assert_eq!(fake.control_writes, 0);

        // Cross-unit reuse: a token minted for this aperture does
        // not transfer to a different accessor/unit pair.
        let verified =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let mut other = FakeUnitRegisters::amdvi(0xfed8_1000, 0, Some(0));
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(
                &mut owner,
                &mut other,
                declared_amdvi(0xfed8_1000),
                0,
                8,
                verified,
            ),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(other.control_writes, 0);

        // Stale (superseded) and revoked tokens refuse; a fresh
        // publish for the unit enables again.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let stale =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let current =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, stale),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);
        revoke_amdvi_bases_verified(&mut owner);
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, current),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);
        let fresh =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let after =
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, fresh).unwrap();
        assert!(after.firmware_enabled);

        // Publication refuses while translation is already on...
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, AMDVI_CONTROL_IOMMU_ENABLE, Some(0));
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::UnitAlreadyEnabled)
        );
        assert_eq!(fake.base_registers, [0; 3]);

        // ...and while a dependent engine is running.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.status = AMDVI_STATUS_COMMAND_BUFFER_RUNNING;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.base_registers, [0; 3]);

        // EventLogRun alone (no CmdBufRun) also refuses publish.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.status = AMDVI_STATUS_EVENT_LOG_RUNNING;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.base_registers, [0; 3]);

        // Segment binding: same aperture, wrong segment refuses.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let verified =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        let accesses_before = fake.accesses;
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(
                &mut owner,
                &mut fake,
                DeclaredUnit { segment: 9, ..unit },
                0,
                8,
                verified,
            ),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.accesses, accesses_before);
        assert_eq!(fake.control_writes, 0);

        // Enable-class CONTROL bit set with Run bits clear still
        // refuses publish (engine-starting transient).
        let mut fake =
            FakeUnitRegisters::amdvi(0xfed8_0000, AMDVI_CONTROL_COMMAND_BUFFER_ENABLE, Some(0));
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.base_registers, [0; 3]);

        // Nonzero ring head refuses publish.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.heads[0] = 1;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.base_registers, [0; 3]);

        // A failed publish still supersedes the prior token: the
        // generation is claimed before the base writes, so the
        // corrupt-readback failure kills token1 fail-closed.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let prior =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
        fake.corrupt_base_readback = true;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::BasesVerificationFailed)
        );
        fake.corrupt_base_readback = false;
        let writes_before = fake.control_writes;
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, prior),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, writes_before);

        // Mutation after the first quiescence snapshot (CONTROL
        // read 1) sets CmdBufEn: the post-write quiescence
        // recheck refuses and mints no token (bases were written).
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.control_mutation = Some((1, AMDVI_CONTROL_COMMAND_BUFFER_ENABLE));
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.base_registers, [0x1000, 0x2000, 0x3000]);
        assert_eq!(fake.control_writes, 0);

        // Slot exhaustion: fed8_0000 holds one slot, 15 fresh
        // bases fill the table, and the next claim refuses before
        // any register access (slots are never freed in
        // production, so counters stay monotonic).
        let mut held = std::vec::Vec::new();
        for index in 0..15u64 {
            let base = 0xfeda_0000 + index * 0x1000;
            held.push(
                claim_amdvi_unit(DeclaredUnit {
                    segment: 0,
                    register_base: base,
                    physical_address_width: 48,
                })
                .unwrap(),
            );
        }
        // Each owner holds the unit it claimed.
        for (index, owner) in held.iter().enumerate() {
            assert_eq!(owner.register_base(), 0xfeda_0000 + index as u64 * 0x1000);
        }
        assert_eq!(
            claim_amdvi_unit(DeclaredUnit {
                segment: 0,
                register_base: 0xfeda_f000,
                physical_address_width: 48,
            })
            .err(),
            Some(IommuError::DeviceMismatch)
        );
    }

    #[test]
    fn amdvi_counters_never_wrap_or_return_to_a_minted_value() {
        let counter = AtomicU64::new(OWNERSHIP_COUNTER_LIMIT - 1);
        assert_eq!(mint_ownership_counter(&counter), Ok(OWNERSHIP_COUNTER_LIMIT));
        // At the limit the mint refuses and drives the counter to
        // the terminal value, killing the token minted at the limit.
        assert_eq!(
            mint_ownership_counter(&counter),
            Err(IommuError::PublicationGenerationExhausted)
        );
        assert_eq!(counter.load(Ordering::SeqCst), u64::MAX);
        advance_ownership_counter(&counter);
        assert_eq!(counter.load(Ordering::SeqCst), u64::MAX);
        assert_eq!(
            mint_ownership_counter(&counter),
            Err(IommuError::PublicationGenerationExhausted)
        );
        assert_eq!(counter.load(Ordering::SeqCst), u64::MAX);
        // An advance from LIMIT saturates at MAX, never 0.
        let counter = AtomicU64::new(OWNERSHIP_COUNTER_LIMIT);
        advance_ownership_counter(&counter);
        assert_eq!(counter.load(Ordering::SeqCst), u64::MAX);
    }

    #[test]
    fn amdvi_publication_generation_exhaustion_fails_closed() {
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);
        let mut owner = claim_amdvi_unit(unit).unwrap();
        // Two short of the limit: one more publish mints the last
        // usable generation and its token still enables.
        AMDVI_OWNERSHIP.generations[owner.slot].store(OWNERSHIP_COUNTER_LIMIT - 1, Ordering::SeqCst);
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let last =
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000)
                .unwrap();
        assert_eq!(last.generation, OWNERSHIP_COUNTER_LIMIT);
        // A further publish refuses before any base write and the
        // refusal itself kills the token minted at the limit.
        let mut next = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut next, unit, 0x4000, 0x5000, 0x6000),
            Err(IommuError::PublicationGenerationExhausted)
        );
        assert_eq!(next.base_registers, [0; 3]);
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, last),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);
        // Revokes saturate: the generation never wraps back to 0
        // (or to any minted value) however often they run.
        for _ in 0..4 {
            revoke_amdvi_bases_verified(&mut owner);
        }
        assert_eq!(AMDVI_OWNERSHIP.generations[owner.slot].load(Ordering::SeqCst), u64::MAX);
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, last),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);

        // Owner epochs follow the same rule: an exhausted epoch
        // refuses the claim and leaves the unit unowned (a retry
        // reports exhaustion again, never `UnitBusy`).
        let other = declared_amdvi(0xfed8_1000);
        let probe = claim_amdvi_unit(other).unwrap();
        let slot = probe.slot;
        drop(probe);
        AMDVI_OWNERSHIP.epochs[slot].store(OWNERSHIP_COUNTER_LIMIT, Ordering::SeqCst);
        assert_eq!(
            claim_amdvi_unit(other).err(),
            Some(IommuError::PublicationGenerationExhausted)
        );
        assert!(!AMDVI_OWNERSHIP.owned[slot].load(Ordering::SeqCst));
        assert_eq!(
            claim_amdvi_unit(other).err(),
            Some(IommuError::PublicationGenerationExhausted)
        );
        assert_eq!(AMDVI_OWNERSHIP.epochs[slot].load(Ordering::SeqCst), u64::MAX);
    }

    #[test]
    fn amdvi_unit_ownership_is_exclusive_and_tokens_are_owner_bound() {
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);
        assert_eq!(
            claim_amdvi_unit(DeclaredUnit { register_base: 0, ..unit }).err(),
            Some(IommuError::InvalidRegisterBase)
        );
        let mut first = claim_amdvi_unit(unit).unwrap();
        // A second claim, also under another segment for the same
        // aperture, refuses without waiting.
        assert_eq!(claim_amdvi_unit(unit).err(), Some(IommuError::UnitBusy));
        assert_eq!(
            claim_amdvi_unit(DeclaredUnit { segment: 7, ..unit }).err(),
            Some(IommuError::UnitBusy)
        );
        // An owner does not transfer to another unit or accessor:
        // refused before any register access.
        let mut foreign = FakeUnitRegisters::amdvi(0xfed8_1000, 0, Some(0));
        assert_eq!(
            publish_and_verify_amdvi_bases(
                &mut first,
                &mut foreign,
                declared_amdvi(0xfed8_1000),
                0x1000,
                0x2000,
                0x3000,
            ),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(foreign.accesses, 0);
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let token =
            publish_and_verify_amdvi_bases(&mut first, &mut fake, unit, 0x1000, 0x2000, 0x3000)
                .unwrap();
        assert!(first.bases_may_be_live());
        // Verified shutdown (registers restored by the caller)
        // revokes the token and clears the live-frames record.
        fake.base_registers = [0; 3];
        let target = AmdViShutdownTarget {
            control: 0,
            device_table_base: 0,
            command_buffer_base: 0,
            event_log_base: 0,
        };
        let proof = verify_amdvi_unit_shutdown(&mut first, &mut fake, unit, target, 4).unwrap();
        assert_eq!(proof.register_base(), 0xfed8_0000);
        assert!(!first.bases_may_be_live());
        assert_eq!(fake.control_writes, 0);
        drop(first);

        // A later owner of the same unit never honours the earlier
        // owner's token, even with matching live bases.
        let mut second = claim_amdvi_unit(unit).unwrap();
        fake.base_registers = [0x1000, 0x2000, 0x3000];
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut second, &mut fake, unit, 0, 8, token),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);
        // Even a token whose generation was forged to the current
        // value stays dead: the owner epoch differs.
        let forged = AmdViBasesVerified {
            generation: AMDVI_OWNERSHIP.generations[second.slot].load(Ordering::SeqCst),
            ..token
        };
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut second, &mut fake, unit, 0, 8, forged),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);
        // Its own fresh token enables.
        let mut fresh = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let own =
            publish_and_verify_amdvi_bases(&mut second, &mut fresh, unit, 0x1000, 0x2000, 0x3000)
                .unwrap();
        assert!(
            enable_amdvi_unit_os_after_bases_verified(&mut second, &mut fresh, unit, 0, 8, own)
                .unwrap()
                .firmware_enabled
        );
    }

    #[test]
    fn amdvi_owner_dropped_with_live_frames_poisons_the_unit() {
        let _state = amdvi_state_guard();
        // Quiescence refusal happens before the generation is
        // minted and before any base write: nothing became live,
        // so dropping the owner does not poison.
        let unit = declared_amdvi(0xfed8_0000);
        let mut owner = claim_amdvi_unit(unit).unwrap();
        let mut running = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        running.status = AMDVI_STATUS_COMMAND_BUFFER_RUNNING;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut running, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::DeviceMismatch)
        );
        assert!(!owner.bases_may_be_live());
        drop(owner);
        let mut owner = claim_amdvi_unit(unit).unwrap();

        // A failed publish may have written bases: the owner
        // records live frames and its drop poisons the unit.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.corrupt_base_readback = true;
        assert_eq!(
            publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000),
            Err(IommuError::BasesVerificationFailed)
        );
        assert!(owner.bases_may_be_live());
        drop(owner);
        assert_eq!(claim_amdvi_unit(unit).err(), Some(IommuError::UnitOwnershipPoisoned));
        assert_eq!(claim_amdvi_unit(unit).err(), Some(IommuError::UnitOwnershipPoisoned));

        // Same for a successful publish whose shutdown was never
        // verified (another unit, so the first poison stays put).
        let other = declared_amdvi(0xfed8_1000);
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_1000, 0, Some(0));
        let (owner, _token) = owned_published(&mut fake, other);
        drop(owner);
        assert_eq!(claim_amdvi_unit(other).err(), Some(IommuError::UnitOwnershipPoisoned));
    }

    #[test]
    fn amdvi_shutdown_proof_requires_stable_stopped_restored_readbacks() {
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);
        let restored = AmdViShutdownTarget {
            control: 0,
            device_table_base: 0,
            command_buffer_base: 0,
            event_log_base: 0,
        };
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let (mut owner, token) = owned_published(&mut fake, unit);
        let accesses = fake.accesses;
        // A target that leaves translation or an engine enabled is
        // not a shutdown; a zero budget refuses; both before access.
        for bits in [
            AMDVI_CONTROL_IOMMU_ENABLE,
            AMDVI_CONTROL_COMMAND_BUFFER_ENABLE,
            AMDVI_CONTROL_EVENT_LOG_ENABLE,
        ] {
            assert_eq!(
                verify_amdvi_unit_shutdown(
                    &mut owner,
                    &mut fake,
                    unit,
                    AmdViShutdownTarget { control: bits, ..restored },
                    4
                ),
                Err(IommuError::InvalidControlBits)
            );
        }
        assert_eq!(
            verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 0),
            Err(IommuError::InvalidPollBudget)
        );
        assert_eq!(fake.accesses, accesses);
        // Bases still pointing at the published frames.
        assert_eq!(
            verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        fake.base_registers = [0; 3];
        // An engine still running.
        fake.status = AMDVI_STATUS_EVENT_LOG_RUNNING;
        assert_eq!(
            verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        fake.status = 0;
        // CONTROL differing from the restore target.
        fake.control = AMDVI_CONTROL_IOMMU_ENABLE;
        assert_eq!(
            verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        // A single stopped sample is not enough: CONTROL flips to
        // stopped only on the last budgeted read.
        fake.control_reads = 0;
        fake.control_mutation = Some((3, 0));
        assert_eq!(
            verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        fake.control_mutation = None;
        // A non-empty ring.
        fake.heads[3] = 0x20;
        assert_eq!(
            verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        fake.heads[3] = 0;
        // Every failure left the frames recorded live and the token
        // valid; no register was written by any attempt.
        assert!(owner.bases_may_be_live());
        assert_eq!(fake.control_writes, 0);
        assert_eq!(token.generation, AMDVI_OWNERSHIP.generations[owner.slot].load(Ordering::SeqCst));
        // Stable stopped readbacks: proof, token revoked.
        verify_amdvi_unit_shutdown(&mut owner, &mut fake, unit, restored, 4).unwrap();
        assert!(!owner.bases_may_be_live());
        fake.base_registers = [0x1000, 0x2000, 0x3000];
        assert_eq!(
            enable_amdvi_unit_os_after_bases_verified(&mut owner, &mut fake, unit, 0, 8, token),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.control_writes, 0);
    }

    #[test]
    fn amdvi_set_producer_requires_current_owner_bound_tokens_for_every_unit() {
        let _state = amdvi_state_guard();
        let units = [declared_amdvi(0xfed8_0000), declared_amdvi(0xfed8_1000)];
        let mut declared = DeclaredUnits::ivrs();
        for unit in units {
            declared.push(unit);
        }
        let mut first = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let mut second = FakeUnitRegisters::amdvi(0xfed8_1000, 0, Some(0));
        let (mut first_owner, first_bases) = owned_published(&mut first, units[0]);
        let (mut second_owner, second_bases) = owned_published(&mut second, units[1]);
        let (first_accesses, second_accesses) = (first.accesses, second.accesses);

        // Missing owner/token for a declared unit.
        assert_eq!(
            enable_amdvi_units_os(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner],
                &[first_bases],
                &declared,
                0,
                8,
            ),
            Err(IommuError::DeviceMismatch)
        );
        // Tokens presented in the wrong order.
        assert_eq!(
            enable_amdvi_units_os(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner, &mut second_owner],
                &[second_bases, first_bases],
                &declared,
                0,
                8,
            ),
            Err(IommuError::DeviceMismatch)
        );
        // Owners presented in the wrong order.
        assert_eq!(
            enable_amdvi_units_os(
                &mut [&mut first, &mut second],
                &mut [&mut second_owner, &mut first_owner],
                &[first_bases, second_bases],
                &declared,
                0,
                8,
            ),
            Err(IommuError::DeviceMismatch)
        );
        // One revoked token refuses the whole set; every refusal so
        // far happened before any register access.
        revoke_amdvi_bases_verified(&mut second_owner);
        assert_eq!(
            enable_amdvi_units_os(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner, &mut second_owner],
                &[first_bases, second_bases],
                &declared,
                0,
                8,
            ),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!((first.accesses, second.accesses), (first_accesses, second_accesses));
        // Bases re-pointed after the token was minted: refused at
        // the per-unit re-check, before that unit's CONTROL write.
        let second_bases =
            publish_and_verify_amdvi_bases(&mut second_owner, &mut second, units[1], 0x1000, 0x2000, 0x3000)
                .unwrap();
        second.base_registers[2] = 0x7000;
        assert_eq!(
            enable_amdvi_units_os(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner, &mut second_owner],
                &[first_bases, second_bases],
                &declared,
                0,
                8,
            ),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(second.control_writes, 0);
    }

    #[test]
    fn amdvi_set_producer_token_is_bound_and_goes_stale_with_its_owner() {
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);
        let mut declared = DeclaredUnits::ivrs();
        declared.push(unit);
        let enable = |owner: &mut AmdViUnitOwner, fake: &mut FakeUnitRegisters| {
            let bases =
                publish_and_verify_amdvi_bases(owner, fake, unit, 0x1000, 0x2000, 0x3000).unwrap();
            enable_amdvi_units_os(&mut [fake], &mut [owner], &[bases], &declared, 0, 8).unwrap()
        };

        // Fresh token: right family, the declared unit's segment
        // only, complete counts, current.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let mut owner = claim_amdvi_unit(unit).unwrap();
        let token = enable(&mut owner, &mut fake);
        assert_eq!(token.family(), FirmwareIommuBackend::AmdVi);
        assert_eq!((token.enabled(), token.declared()), (1, 1));
        assert!(token.covers_segment(1));
        assert!(!token.covers_segment(0) && !token.covers_segment(2));
        assert!(token.is_current());
        // The token records the device table it published, keyed by
        // (segment, register base); any other unit has no root.
        assert_eq!(token.translation_root_of(1, 0xfed8_0000), Some(0x1000));
        assert_eq!(token.translation_root_of(0, 0xfed8_0000), None);
        assert_eq!(token.translation_root_of(1, 0xfed8_1000), None);

        // Revoking the bases makes the token stale, and re-publishing
        // under the same owner does not resurrect it.
        // (Publication on the still-running unit is refused first.)
        revoke_amdvi_bases_verified(&mut owner);
        assert!(!token.is_current());
        assert!(publish_and_verify_amdvi_bases(
            &mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000
        )
        .is_err());
        fake.en_pending = None;
        fake.control = 0;
        publish_and_verify_amdvi_bases(&mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000)
            .unwrap();
        assert!(!token.is_current());

        // Verified shutdown makes a fresh token stale.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let token = enable(&mut owner, &mut fake);
        assert!(token.is_current());
        fake.en_pending = None;
        fake.control = 0;
        fake.base_registers = [0; 3];
        verify_amdvi_unit_shutdown(
            &mut owner,
            &mut fake,
            unit,
            AmdViShutdownTarget {
                control: 0,
                device_table_base: 0,
                command_buffer_base: 0,
                event_log_base: 0,
            },
            4,
        )
        .unwrap();
        assert!(!token.is_current());

        // Dropping the owner (with frames still possibly live)
        // makes a fresh token stale, and a later owner of the same
        // unit does not revive it.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let token = enable(&mut owner, &mut fake);
        assert!(token.is_current());
        drop(owner);
        assert!(!token.is_current());
        assert_eq!(
            claim_amdvi_unit(unit).err(),
            Some(IommuError::UnitOwnershipPoisoned)
        );
        assert!(!token.is_current());
    }


    fn vtd_owned_published(
        fake: &mut FakeUnitRegisters,
        unit: DeclaredUnit,
        root: u64,
    ) -> (VtdUnitOwner, VtdRootTableVerified) {
        let mut owner = claim_vtd_unit(unit).unwrap();
        let token = publish_and_verify_vtd_root_table(&mut owner, fake, unit, root, 8).unwrap();
        (owner, token)
    }

    /// Minimal VT-d register model for the domain IOTLB flush: GSTS,
    /// RTADDR, CAP, ECAP and an IOTLB register at ECAP.IRO*16+8 whose
    /// IVT clears after `clear_after` reads and reports `actual` as IAIG.
    struct IotlbFake {
        base: u64,
        gsts: u32,
        rtaddr: u64,
        cap: u64,
        ecap: u64,
        iotlb: u64,
        clear_after: Option<usize>,
        pending_reads: usize,
        actual: u64,
        writes: Vec<(u64, u64)>,
        /// Context command register (ADR-0156): a write completes at once
        /// with `ccmd_actual` as CAIG unless `ccmd_completes` is false.
        ccmd: u64,
        ccmd_completes: bool,
        ccmd_actual: u64,
    }

    impl IotlbFake {
        const IOTLB: u64 = 0xf0 + 8;

        fn translating(base: u64, rtaddr: u64) -> Self {
            Self {
                base,
                gsts: VTD_GSTS_TRANSLATION_ENABLED | VTD_GSTS_ROOT_TABLE_SET,
                rtaddr,
                cap: 6,
                ecap: (0xf0 / 16) << VTD_ECAP_IRO_SHIFT,
                iotlb: 0,
                clear_after: Some(1),
                pending_reads: 0,
                actual: VTD_IOTLB_ACTUAL_DOMAIN,
                writes: Vec::new(),
                ccmd: 0,
                ccmd_completes: true,
                ccmd_actual: VTD_CCMD_ACTUAL_GLOBAL,
            }
        }
    }

    impl IommuUnitRegisters for IotlbFake {
        fn register_base(&self) -> u64 {
            self.base
        }

        fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
            match offset {
                VTD_REG_GSTS => Ok(self.gsts),
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write32(&mut self, _offset: u64, _value: u32) -> Result<(), IommuError> {
            Err(IommuError::RegisterOutOfRange)
        }

        fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
            match offset {
                VTD_REG_RTADDR => Ok(self.rtaddr),
                VTD_REG_CAP => Ok(self.cap),
                VTD_REG_ECAP => Ok(self.ecap),
                VTD_REG_CCMD => Ok(self.ccmd),
                Self::IOTLB => {
                    if self.iotlb & VTD_IOTLB_INVALIDATE != 0 {
                        if self.clear_after == Some(self.pending_reads) {
                            self.iotlb = (self.iotlb & !VTD_IOTLB_INVALIDATE & !VTD_IOTLB_ACTUAL_MASK)
                                | self.actual;
                        } else {
                            self.pending_reads += 1;
                        }
                    }
                    Ok(self.iotlb)
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
            self.writes.push((offset, value));
            match offset {
                Self::IOTLB => {
                    self.iotlb = value;
                    self.pending_reads = 0;
                    Ok(())
                }
                VTD_REG_CCMD => {
                    self.ccmd = if self.ccmd_completes {
                        (value & !VTD_CCMD_INVALIDATE & !VTD_CCMD_ACTUAL_MASK) | self.ccmd_actual
                    } else {
                        value
                    };
                    Ok(())
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }
    }

    pub(super) fn pending_publish_on(
        unit_base: u64,
        domain_id: u16,
    ) -> (crate::dma_protection::DmaDomain<2>, crate::dma_protection::InvalidationRequest) {
        use crate::dma_protection::{DmaDomain, DmaPermissions, DomainIdLease, PciDevice};
        let device = PciDevice { segment: 0, bus: 0, device: 4, function: 0 };
        let lease = DomainIdLease::host_test_fixture(unit_base, domain_id);
        let endpoint = crate::acpi_tables::TranslatedEndpoint::host_test_fixture(
            device.segment,
            device.bus,
            device.device,
            device.function,
            unit_base,
        );
        let mut domain = DmaDomain::<2>::new(&endpoint, lease, 48).unwrap();
        let (_, request) = domain
            .map(0x1000, 0x40_000, 0x1000, DmaPermissions { device_read: true, device_write: false })
            .unwrap();
        (domain, request)
    }

    #[test]
    fn domain_iotlb_flush_mints_evidence_that_completes_exactly_its_request() {
        use crate::dma_protection::{DmaAccess, DmaError, InvalidationCompletion};
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let (mut domain, request) = pending_publish_on(0xfeda_0000, 5);
        let device = request.device();

        let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
        let evidence = flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(request), 4).unwrap();
        // Exactly one write: IVT | domain-selective | DID 5, at IRO*16+8.
        assert_eq!(
            fake.writes,
            [(IotlbFake::IOTLB, VTD_IOTLB_INVALIDATE | VTD_IOTLB_DOMAIN_REQUEST | (5 << 32))]
        );
        assert_eq!(evidence.request(), request);
        assert_eq!(evidence.register_base(), 0xfeda_0000);
        assert_eq!(evidence.granularity(), VtdIotlbGranularity::Domain);
        assert_eq!(domain.record_invalidation_complete(evidence), Ok(InvalidationCompletion::Published));
        assert!(domain.permits_access(device, 0x1000, 0x1000, DmaAccess::DeviceRead));

        // Global escalation also covers the domain.
        let (mut second, request) = pending_publish_on(0xfeda_0000, 5);
        let mut global = IotlbFake::translating(0xfeda_0000, 0x30_000);
        global.actual = VTD_IOTLB_ACTUAL_GLOBAL;
        let evidence = flush_with_path(&owner, &root, &mut global, DmaTablesApplied::host_test_fixture(request), 4).unwrap();
        assert_eq!(evidence.granularity(), VtdIotlbGranularity::Global);
        // Evidence minted for the second domain's request is refused by
        // the first domain (another instance), and a fresh flush for that
        // request completes the second domain.
        assert_eq!(
            domain.record_invalidation_complete(evidence),
            Err(DmaError::InvalidationOutOfOrder)
        );
        let mut third = IotlbFake::translating(0xfeda_0000, 0x30_000);
        let evidence = flush_with_path(&owner, &root, &mut third, DmaTablesApplied::host_test_fixture(request), 4).unwrap();
        assert_eq!(second.record_invalidation_complete(evidence), Ok(InvalidationCompletion::Published));
    }

    #[test]
    fn domain_iotlb_flush_refuses_before_writing_when_the_unit_or_token_is_wrong() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfedb_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfedb_0000, 0, None);
        let (mut owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let (_domain, request) = pending_publish_on(0xfedb_0000, 5);
        let (_wide, wide_request) = pending_publish_on(0xfedb_0000, 300);

        let cases: [(&str, fn(&mut IotlbFake), IommuError); 9] = [
            ("foreign aperture", |f| f.base = 0xfedc_0000, IommuError::DeviceMismatch),
            ("translation off", |f| f.gsts = VTD_GSTS_ROOT_TABLE_SET, IommuError::DeviceMismatch),
            ("no root table", |f| f.gsts = VTD_GSTS_TRANSLATION_ENABLED, IommuError::DeviceMismatch),
            (
                "queued invalidation on",
                |f| f.gsts |= VTD_GSTS_QUEUED_INVALIDATION,
                IommuError::DeviceMismatch,
            ),
            ("dead registers", |f| f.gsts = u32::MAX, IommuError::UnresponsiveRegisters),
            ("other root table", |f| f.rtaddr = 0x31_000, IommuError::BasesVerificationFailed),
            ("reserved CAP.ND", |f| f.cap = 7, IommuError::DeviceMismatch),
            ("IRO over the register block", |f| f.ecap = 0, IommuError::DeviceMismatch),
            (
                "invalidation already in flight",
                |f| f.iotlb = VTD_IOTLB_INVALIDATE,
                IommuError::DeviceMismatch,
            ),
        ];
        for (name, mutate, expected) in cases {
            let mut fake = IotlbFake::translating(0xfedb_0000, 0x30_000);
            mutate(&mut fake);
            assert_eq!(
                flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(request), 4).err(),
                Some(expected),
                "{name}"
            );
            assert!(fake.writes.is_empty(), "{name}");
        }

        // ADR-0141: a request whose domain is bound to another unit is
        // refused on this unit, with no write.
        let (_elsewhere, foreign_unit) = pending_publish_on(0xfedc_0000, 5);
        let mut fake = IotlbFake::translating(0xfedb_0000, 0x30_000);
        assert_eq!(
            flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(foreign_unit), 4).err(),
            Some(IommuError::DeviceMismatch)
        );
        assert!(fake.writes.is_empty());

        // CAP.ND = 0 supports 16 domains: id 300 is beyond it.
        let mut narrow = IotlbFake::translating(0xfedb_0000, 0x30_000);
        narrow.cap = 0;
        assert_eq!(
            flush_with_path(&owner, &root, &mut narrow, DmaTablesApplied::host_test_fixture(wide_request), 4).err(),
            Some(IommuError::InvalidDomain)
        );
        assert!(narrow.writes.is_empty());

        let mut fake = IotlbFake::translating(0xfedb_0000, 0x30_000);
        assert_eq!(
            flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(request), 0).err(),
            Some(IommuError::InvalidPollBudget)
        );
        assert!(fake.writes.is_empty());

        // A revoked root token is stale: refuse with no write.
        revoke_vtd_root_table_verified(&mut owner);
        let mut fake = IotlbFake::translating(0xfedb_0000, 0x30_000);
        assert_eq!(
            flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(request), 4).err(),
            Some(IommuError::BasesVerificationFailed)
        );
        assert!(fake.writes.is_empty());
    }

    #[test]
    fn domain_iotlb_flush_refuses_timeouts_and_unperformed_granularity() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfedd_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfedd_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let (_domain, request) = pending_publish_on(0xfedd_0000, 5);

        let mut stuck = IotlbFake::translating(0xfedd_0000, 0x30_000);
        stuck.clear_after = None;
        assert_eq!(
            flush_with_path(&owner, &root, &mut stuck, DmaTablesApplied::host_test_fixture(request), 8).err(),
            Some(IommuError::EnableTimeout)
        );
        assert_eq!(stuck.writes.len(), 1);

        // Completion on the last allowed poll is accepted; one later is not.
        let mut slow = IotlbFake::translating(0xfedd_0000, 0x30_000);
        slow.clear_after = Some(3);
        assert!(flush_with_path(&owner, &root, &mut slow, DmaTablesApplied::host_test_fixture(request), 4).is_ok());
        let mut slower = IotlbFake::translating(0xfedd_0000, 0x30_000);
        slower.clear_after = Some(4);
        assert_eq!(
            flush_with_path(&owner, &root, &mut slower, DmaTablesApplied::host_test_fixture(request), 4).err(),
            Some(IommuError::EnableTimeout)
        );

        // IAIG 00 (not performed) and 11 (page-selective, finer than
        // asked) do not prove the domain was flushed.
        for actual in [0, 3 << 57] {
            let mut fake = IotlbFake::translating(0xfedd_0000, 0x30_000);
            fake.actual = actual;
            assert_eq!(
                flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(request), 4).err(),
                Some(IommuError::DeviceMismatch)
            );
        }
    }

    #[test]
    fn domain_iotlb_flush_requires_a_live_owner() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfede_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfede_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let (_domain, request) = pending_publish_on(0xfede_0000, 5);
        // Reset ownership state behind the owner's back (as a test
        // stand-in for the slot being torn down): the owner is not live.
        VTD_OWNERSHIP.reset();
        let mut fake = IotlbFake::translating(0xfede_0000, 0x30_000);
        assert_eq!(
            flush_with_path(&owner, &root, &mut fake, DmaTablesApplied::host_test_fixture(request), 4).err(),
            Some(IommuError::UnitBusy)
        );
        assert!(fake.writes.is_empty());
        core::mem::forget(owner);
    }

    #[test]
    fn vtd_root_publication_requires_an_idle_unit_and_verified_readbacks() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfed9_0000);
        let mut owner = claim_vtd_unit(unit).unwrap();

        // Argument refusals happen before any register access and
        // leave the owner not live.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, None);
        for (root, polls) in [(0x10_000, 0), (0, 8), (0x10_800, 8), (1 << 48, 8)] {
            assert!(publish_and_verify_vtd_root_table(&mut owner, &mut fake, unit, root, polls)
                .is_err());
        }
        let mut foreign = FakeUnitRegisters::vtd(0xfed9_1000, 0, None);
        assert_eq!(
            publish_and_verify_vtd_root_table(&mut owner, &mut foreign, unit, 0x10_000, 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!((fake.accesses, foreign.accesses), (0, 0));
        assert!(!owner.root_may_be_live());

        // Not idle: translation on, root already set, or any other
        // status bit set. Refused after one GSTS read, no writes.
        for (gsts, error) in [
            (VTD_GSTS_TRANSLATION_ENABLED, IommuError::UnitAlreadyEnabled),
            (VTD_GSTS_ROOT_TABLE_SET, IommuError::DeviceMismatch),
            (1 << 25, IommuError::DeviceMismatch),
            (u32::MAX, IommuError::UnresponsiveRegisters),
        ] {
            let mut busy = FakeUnitRegisters::vtd(0xfed9_0000, gsts, None);
            assert_eq!(
                publish_and_verify_vtd_root_table(&mut owner, &mut busy, unit, 0x10_000, 8),
                Err(error)
            );
            assert_eq!((busy.gcmd_writes, busy.rtaddr), (0, 0));
        }
        assert!(!owner.root_may_be_live());

        // SRTP never completes: timeout, and the owner is marked
        // possibly-live (the RTADDR write was issued).
        let mut stuck = FakeUnitRegisters::vtd(0xfed9_0000, 0, None);
        stuck.srtp_completes = false;
        assert_eq!(
            publish_and_verify_vtd_root_table(&mut owner, &mut stuck, unit, 0x10_000, 8),
            Err(IommuError::EnableTimeout)
        );
        assert!(owner.root_may_be_live());
        // RTADDR readback differs, or the context-cache
        // invalidation never completes: no token.
        let mut corrupt = FakeUnitRegisters::vtd(0xfed9_0000, 0, None);
        corrupt.rtaddr_xor = 0x1000;
        assert_eq!(
            publish_and_verify_vtd_root_table(&mut owner, &mut corrupt, unit, 0x10_000, 8),
            Err(IommuError::BasesVerificationFailed)
        );
        let mut no_cc = FakeUnitRegisters::vtd(0xfed9_0000, 0, None);
        no_cc.ccmd_stuck = true;
        assert_eq!(
            publish_and_verify_vtd_root_table(&mut owner, &mut no_cc, unit, 0x10_000, 8),
            Err(IommuError::EnableTimeout)
        );

        // Clean publication: SRTP alone, RTADDR set, global
        // context invalidation issued and completed.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, None);
        let token =
            publish_and_verify_vtd_root_table(&mut owner, &mut fake, unit, 0x10_000, 8).unwrap();
        assert_eq!(fake.gcmd_last, VTD_GCMD_SET_ROOT_TABLE);
        assert_eq!(fake.rtaddr, 0x10_000);
        assert_eq!(fake.ccmd, VTD_CCMD_GLOBAL);
        assert_eq!(token.root_table_address(), 0x10_000);
        assert_eq!(token.register_base(), 0xfed9_0000);
        assert_eq!(token.generation, VTD_OWNERSHIP.generations[owner.slot].load(Ordering::SeqCst));
        // A second publication on the same unit refuses: RTPS is
        // already set, so its completion could not be observed.
        assert_eq!(
            publish_and_verify_vtd_root_table(&mut owner, &mut fake, unit, 0x20_000, 8),
            Err(IommuError::DeviceMismatch)
        );
    }

    #[test]
    fn vtd_gated_enable_requires_a_current_owner_bound_root_token() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfed9_0000);
        let other = declared_vtd(0xfed9_1000);
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let mut other_fake = FakeUnitRegisters::vtd(0xfed9_1000, 0, Some(0));
        let (mut owner, token) = vtd_owned_published(&mut fake, unit, 0x10_000);
        let (mut other_owner, other_token) = vtd_owned_published(&mut other_fake, other, 0x30_000);
        let accesses = fake.accesses;

        // Another unit's token, a zero budget, and another unit's
        // owner refuse with zero register accesses.
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, other_token),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 0, token),
            Err(IommuError::InvalidPollBudget)
        );
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut other_owner, &mut fake, unit, 8, token),
            Err(IommuError::DeviceMismatch)
        );
        // Revoked token: refused, zero accesses.
        revoke_vtd_root_table_verified(&mut owner);
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!(fake.accesses, accesses);

        // Fresh owner on a fresh unit: RTADDR re-pointed after the
        // token was minted refuses before the TE write.
        drop(owner);
        let unit = declared_vtd(0xfed9_2000);
        let mut fake = FakeUnitRegisters::vtd(0xfed9_2000, 0, Some(0));
        let (mut owner, token) = vtd_owned_published(&mut fake, unit, 0x10_000);
        let writes = fake.gcmd_writes;
        fake.rtaddr = 0x50_000;
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token),
            Err(IommuError::BasesVerificationFailed)
        );
        // RTPS no longer set (the root pointer was lost) refuses.
        fake.rtaddr = 0x10_000;
        fake.gsts &= !VTD_GSTS_ROOT_TABLE_SET;
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token),
            Err(IommuError::DeviceMismatch)
        );
        fake.gsts |= VTD_GSTS_ROOT_TABLE_SET;
        // An unexpected status bit (here interrupt remapping status)
        // refuses too.
        fake.gsts |= 1 << 25;
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.gcmd_writes, writes);
        fake.gsts &= !(1 << 25);
        let after =
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token).unwrap();
        assert!(after.translation_enabled && after.root_table_set);
        assert_eq!(fake.gcmd_last, VTD_GCMD_TRANSLATION_ENABLE);
        // Enabled: a second gated enable refuses as already enabled.
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token),
            Err(IommuError::UnitAlreadyEnabled)
        );
        drop(other_owner);
        // owner dropped with a possibly-live root: poisoned.
        drop(owner);
        assert_eq!(claim_vtd_unit(unit).err(), Some(IommuError::UnitOwnershipPoisoned));
    }

    #[test]
    fn vtd_shutdown_proof_requires_stable_translation_off() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfed9_0000);
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let (mut owner, token) = vtd_owned_published(&mut fake, unit, 0x10_000);
        enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token).unwrap();

        assert_eq!(
            verify_vtd_unit_shutdown(&mut owner, &mut fake, unit, 0),
            Err(IommuError::InvalidPollBudget)
        );
        // Translation still on: not verified, owner still live-root.
        assert_eq!(
            verify_vtd_unit_shutdown(&mut owner, &mut fake, unit, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        assert!(owner.root_may_be_live());
        // Off but another status bit set: not verified either.
        fake.gsts = VTD_GSTS_ROOT_TABLE_SET | (1 << 26);
        assert_eq!(
            verify_vtd_unit_shutdown(&mut owner, &mut fake, unit, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        // One good read followed by translation coming back on is
        // not a verified shutdown.
        fake.gsts = VTD_GSTS_ROOT_TABLE_SET;
        fake.gsts_mutation = Some((
            fake.gsts_reads + 1,
            VTD_GSTS_ROOT_TABLE_SET | VTD_GSTS_TRANSLATION_ENABLED,
        ));
        assert_eq!(
            verify_vtd_unit_shutdown(&mut owner, &mut fake, unit, 4),
            Err(IommuError::ShutdownNotVerified)
        );
        assert!(owner.root_may_be_live());
        // A bad read, then two good ones, is.
        fake.gsts = VTD_GSTS_ROOT_TABLE_SET | VTD_GSTS_TRANSLATION_ENABLED;
        fake.gsts_mutation = Some((fake.gsts_reads + 1, VTD_GSTS_ROOT_TABLE_SET));
        fake.te_reads_until_clear = None;
        let proof = verify_vtd_unit_shutdown(&mut owner, &mut fake, unit, 4).unwrap();
        assert_eq!(proof.register_base(), 0xfed9_0000);
        assert!(!owner.root_may_be_live());
        // The token is revoked and the owner drops without poison.
        assert_eq!(
            enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit, 8, token),
            Err(IommuError::BasesVerificationFailed)
        );
        drop(owner);
        assert!(claim_vtd_unit(unit).is_ok());
    }

    #[test]
    fn vtd_set_producer_binds_tokens_and_goes_stale_with_its_owner() {
        let _state = amdvi_state_guard();
        let units = [declared_vtd(0xfed9_0000), declared_vtd(0xfed9_1000)];
        let mut declared = DeclaredUnits::dmar();
        for unit in units {
            declared.push(unit);
        }
        let mut first = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let mut second = FakeUnitRegisters::vtd(0xfed9_1000, 0, Some(0));
        let (mut first_owner, first_root) = vtd_owned_published(&mut first, units[0], 0x10_000);
        let (mut second_owner, second_root) = vtd_owned_published(&mut second, units[1], 0x20_000);
        let accesses = (first.accesses, second.accesses);

        // Missing, reordered and revoked tokens: zero accesses.
        assert_eq!(
            enable_vtd_units_os_verified(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner],
                &[first_root],
                &declared,
                8,
            ),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(
            enable_vtd_units_os_verified(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner, &mut second_owner],
                &[second_root, first_root],
                &declared,
                8,
            ),
            Err(IommuError::DeviceMismatch)
        );
        // A revoked token on the second unit refuses before the
        // first unit is touched.
        revoke_vtd_root_table_verified(&mut second_owner);
        assert_eq!(
            enable_vtd_units_os_verified(
                &mut [&mut first, &mut second],
                &mut [&mut first_owner, &mut second_owner],
                &[first_root, second_root],
                &declared,
                8,
            ),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!((first.accesses, second.accesses), accesses);
        // Second unit: fresh owner, fresh unit (its root pointer is
        // already latched, so it cannot be re-published).
        drop(second_owner);
        let units = [units[0], declared_vtd(0xfed9_3000)];
        let mut declared = DeclaredUnits::dmar();
        for unit in units {
            declared.push(unit);
        }
        let mut second = FakeUnitRegisters::vtd(0xfed9_3000, 0, Some(0));
        let (mut second_owner, second_root) = vtd_owned_published(&mut second, units[1], 0x20_000);

        let token = enable_vtd_units_os_verified(
            &mut [&mut first, &mut second],
            &mut [&mut first_owner, &mut second_owner],
            &[first_root, second_root],
            &declared,
            8,
        )
        .unwrap();
        assert_eq!(token.family(), FirmwareIommuBackend::IntelVtd);
        assert_eq!((token.enabled(), token.declared()), (2, 2));
        assert!(token.covers_segment(0) && !token.covers_segment(1));
        assert!(token.is_current());
        // Each unit's published root is recorded under its own base.
        assert_eq!(token.translation_root_of(0, 0xfed9_0000), Some(0x10_000));
        assert_eq!(token.translation_root_of(0, 0xfed9_3000), Some(0x20_000));
        assert_eq!(token.translation_root_of(0, 0xfed9_1000), None);
        assert_eq!(token.translation_root_of(1, 0xfed9_0000), None);
        // Revoking either unit's root token makes the set stale.
        revoke_vtd_root_table_verified(&mut second_owner);
        assert!(!token.is_current());

        // An empty declared set yields no result at all.
        let empty = DeclaredUnits::dmar();
        let mut none: [&mut FakeUnitRegisters; 0] = [];
        let mut no_owners: [&mut VtdUnitOwner; 0] = [];
        assert!(enable_vtd_units_os_verified(&mut none, &mut no_owners, &[], &empty, 8).is_err());

        // The ungated host-test producer's result is never current.
        let mut third = FakeUnitRegisters::vtd(0xfed9_2000, 0, Some(0));
        let mut single = DeclaredUnits::dmar();
        single.push(declared_vtd(0xfed9_2000));
        let ungated = enable_vtd_units_os(&mut [&mut third], &single, 8).unwrap();
        assert_eq!(ungated.enabled(), 1);
        assert!(!ungated.is_current());
        // Without a verified root token there is no recorded root.
        assert_eq!(ungated.translation_root_of(0, 0xfed9_2000), None);
    }

    #[test]
    fn vtd_and_amdvi_ownership_tables_are_separate() {
        let _state = amdvi_state_guard();
        let base = 0xfed8_0000;
        let vtd = claim_vtd_unit(declared_vtd(base)).unwrap();
        let amd = claim_amdvi_unit(declared_amdvi(base)).unwrap();
        assert_eq!(claim_vtd_unit(declared_vtd(base)).err(), Some(IommuError::UnitBusy));
        assert_eq!(claim_amdvi_unit(declared_amdvi(base)).err(), Some(IommuError::UnitBusy));
        drop(vtd);
        assert!(claim_vtd_unit(declared_vtd(base)).is_ok());
        drop(amd);
    }

    #[test]
    fn amdvi_concurrent_claims_yield_exactly_one_owner() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Arc, Barrier};
        let _state = amdvi_state_guard();
        let unit = declared_amdvi(0xfed8_0000);
        for _round in 0..32 {
            let barrier = Arc::new(Barrier::new(8));
            let handles: std::vec::Vec<_> = (0..8)
                .map(|_| {
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        barrier.wait();
                        claim_amdvi_unit(unit)
                    })
                })
                .collect();
            let results: std::vec::Vec<_> =
                handles.into_iter().map(|h| h.join().unwrap()).collect();
            let owners = results.iter().filter(|r| r.is_ok()).count();
            assert_eq!(owners, 1);
            assert!(results
                .iter()
                .all(|r| r.is_ok() || r.as_ref().err() == Some(&IommuError::UnitBusy)));
            // Owners drop here unpublished: no poison, next round.
        }

        // Claim / publish / enable / shutdown cycles racing on
        // several threads: at most one thread is ever inside an
        // owned section, and every enabled cycle used its own
        // current token.
        let inside = Arc::new(AtomicUsize::new(0));
        let enabled = Arc::new(AtomicUsize::new(0));
        let handles: std::vec::Vec<_> = (0..6)
            .map(|_| {
                let inside = inside.clone();
                let enabled = enabled.clone();
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        let Ok(mut owner) = claim_amdvi_unit(unit) else {
                            std::thread::yield_now();
                            continue;
                        };
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0);
                        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
                        let token = publish_and_verify_amdvi_bases(
                            &mut owner, &mut fake, unit, 0x1000, 0x2000, 0x3000,
                        )
                        .unwrap();
                        enable_amdvi_unit_os_after_bases_verified(
                            &mut owner, &mut fake, unit, 0, 8, token,
                        )
                        .unwrap();
                        enabled.fetch_add(1, Ordering::SeqCst);
                        // Model the caller's stop/restore writes.
                        fake.en_pending = None;
                        fake.control = 0;
                        fake.base_registers = [0; 3];
                        verify_amdvi_unit_shutdown(
                            &mut owner,
                            &mut fake,
                            unit,
                            AmdViShutdownTarget {
                                control: 0,
                                device_table_base: 0,
                                command_buffer_base: 0,
                                event_log_base: 0,
                            },
                            4,
                        )
                        .unwrap();
                        assert_eq!(inside.fetch_sub(1, Ordering::SeqCst), 1);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert!(enabled.load(Ordering::SeqCst) > 0);
        assert_eq!(claim_amdvi_unit(unit).map(|o| o.bases_may_be_live()), Ok(false));
    }

    #[test]
    fn runtime_amdvi_enable_timeout_and_efr_drift_fail() {
        let unit = declared_amdvi(0xfed8_0000);

        // Enable never reads back within budget.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, None);
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, unit, 0, 3),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(fake.control_writes, 1);
        assert_eq!(fake.control_last & AMDVI_CONTROL_IOMMU_ENABLE, AMDVI_CONTROL_IOMMU_ENABLE);
        // Exact budget: one snapshot read + three poll reads.
        assert_eq!(fake.control_reads, 4);

        // Extended-features drift between before/after snapshots:
        // the unit answering polls is not the unit snapshotted.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.efr_after_write = Some(1 << AMDVI_EFR_HATS_SHIFT);
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, unit, 0, 8),
            Err(IommuError::DeviceMismatch)
        );
    }

    #[test]
    fn runtime_amdvi_enable_units_all_transition() {
        let units = [
            declared_amdvi(0xfed8_0000),
            DeclaredUnit {
                segment: 2,
                register_base: 0xfed8_1000,
                physical_address_width: 48,
            },
        ];
        let mut declared = DeclaredUnits::ivrs();
        for unit in units {
            declared.push(unit);
        }
        let _state = amdvi_state_guard();
        let mut first = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let mut second = FakeUnitRegisters::amdvi(0xfed8_1000, 0, Some(1));
        let (mut first_owner, first_bases) = owned_published(&mut first, units[0]);
        let (mut second_owner, second_bases) = owned_published(&mut second, units[1]);
        let token = enable_amdvi_units_os(
            &mut [&mut first, &mut second],
            &mut [&mut first_owner, &mut second_owner],
            &[first_bases, second_bases],
            &declared,
            0,
            8,
        )
        .unwrap();
        assert_eq!((token.enabled(), token.declared()), (2, 2));
        assert_eq!(first.control_writes, 1);
        assert_eq!(second.control_writes, 1);
    }

    #[test]
    fn runtime_vtd_enable_toggle_never_mints() {
        let unit = declared_vtd(0xfed9_0000);
        // TE reads back once, then clears: two consecutive stable
        // enabled readbacks never occur.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        fake.te_reads_until_clear = Some(0);
        assert_eq!(
            enable_vtd_unit_os(&mut fake, unit, 4),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(fake.gcmd_writes, 1);
    }

    #[test]
    fn runtime_vtd_enable_units_final_sweep_catches_regression() {
        let unit = declared_vtd(0xfed9_0000);
        let mut declared = DeclaredUnits::dmar();
        declared.push(unit);
        // TE survives the poll's two stable reads but clears before
        // the producer's final sweep: no token is minted.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        fake.te_reads_until_clear = Some(1);
        assert_eq!(
            enable_vtd_units_os(&mut [&mut fake], &declared, 8),
            Err(IommuError::DeviceMismatch)
        );
    }

    #[test]
    fn runtime_vtd_enable_units_phase2_fresh_snapshot_refuses() {
        let unit = declared_vtd(0xfed9_0000);
        let mut declared = DeclaredUnits::dmar();
        declared.push(unit);
        // GSTS flips to enabled after the preflight read returns:
        // the fresh snapshot immediately before the write must
        // refuse, and no GCMD write may happen.
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        fake.gsts_mutation = Some((1, VTD_GSTS_TRANSLATION_ENABLED));
        assert_eq!(
            enable_vtd_units_os(&mut [&mut fake], &declared, 8),
            Err(IommuError::UnitAlreadyEnabled)
        );
        assert_eq!(fake.gcmd_writes, 0);
    }

    #[test]
    fn runtime_vtd_enable_units_partial_timeout_mints_nothing() {
        let mut declared = DeclaredUnits::dmar();
        declared.push(declared_vtd(0xfed9_0000));
        declared.push(DeclaredUnit {
            segment: 1,
            register_base: 0xfed9_1000,
            physical_address_width: 48,
        });
        let mut first = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        let mut second = FakeUnitRegisters::vtd(0xfed9_1000, 0, None);
        assert_eq!(
            enable_vtd_units_os(&mut [&mut first, &mut second], &declared, 4),
            Err(IommuError::EnableTimeout)
        );
        // First unit was enabled in hardware; no token was minted
        // for the set (fail-closed wholesale, never partial).
        assert_eq!(first.gcmd_writes, 1);
        assert_eq!(second.gcmd_writes, 1);
    }

    #[test]
    fn runtime_enable_units_materialize_overflow_refuses() {
        // Firmware declares more units than the bounded list can
        // hold: `iter()` truncates while `declared()` reports the
        // true (overflowing) count, so the producer refuses rather
        // than minting for a truncated subset.
        let mut declared = DeclaredUnits::dmar();
        for index in 0..(MAX_DETECTED_IOMMU_UNITS + 1) {
            declared.push(DeclaredUnit {
                segment: 0,
                register_base: 0xfed9_0000 + (index as u64) * 0x1000,
                physical_address_width: 48,
            });
        }
        assert_eq!(declared.declared(), MAX_DETECTED_IOMMU_UNITS + 1);
        let mut fake = FakeUnitRegisters::vtd(0xfed9_0000, 0, Some(0));
        assert_eq!(
            enable_vtd_units_os(&mut [&mut fake], &declared, 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.gcmd_writes, 0);
    }

    #[test]
    fn runtime_amdvi_enable_requires_extra_bits_read_back() {
        let unit = declared_amdvi(0xfed8_0000);
        // Hardware drops CmdBufEn on write: the requested bit never
        // reads back, so no transition may be minted.
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        fake.drop_control_bits = AMDVI_CONTROL_COMMAND_BUFFER_ENABLE;
        assert_eq!(
            enable_amdvi_unit_os(&mut fake, unit, AMDVI_CONTROL_COMMAND_BUFFER_ENABLE, 4),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(fake.control_writes, 1);
    }

    #[test]
    fn runtime_amdvi_enable_units_sweep_catches_event_log_regression() {
        let unit = declared_amdvi(0xfed8_0000);
        let mut declared = DeclaredUnits::ivrs();
        declared.push(unit);
        // EventLogEn live before the enable, cleared after the
        // poll's stable reads land but before the final sweep:
        // the sweep must refuse the token.
        let _state = amdvi_state_guard();
        let mut fake = FakeUnitRegisters::amdvi(0xfed8_0000, 0, Some(0));
        let (mut owner, bases) = owned_published(&mut fake, unit);
        fake.control = AMDVI_CONTROL_EVENT_LOG_ENABLE;
        fake.control_reads = 0;
        fake.control_clear_after_reads = Some((4, AMDVI_CONTROL_EVENT_LOG_ENABLE));
        assert_eq!(
            enable_amdvi_units_os(&mut [&mut fake], &mut [&mut owner], &[bases], &declared, 0, 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(fake.control_writes, 1);
    }

    #[test]
    fn amd_vi_fault_fields_are_decoded_from_one_record() {
        let mut event = [0; 16];
        event[..4].copy_from_slice(&0x4019_u32.to_le_bytes());
        event[4..8].copy_from_slice(&0x2070_0007_u32.to_le_bytes());
        event[8..].copy_from_slice(&0x8_0010_u64.to_le_bytes());
        let fault = AmdViDmaFault::from_event(2, &event).unwrap();
        assert_eq!(
            (fault.requester, fault.domain_id, fault.address),
            (DEVICE, 7, 0x8_0010)
        );
        assert!(fault.page_present);
        assert_eq!(fault.access, Some(DmaAccess::DeviceWrite));
        assert_eq!(fault.permission_denied, Some(true));

        event[4..8].copy_from_slice(&0x2060_0007_u32.to_le_bytes());
        let fault = AmdViDmaFault::from_event(2, &event).unwrap();
        assert!(!fault.page_present);
        assert_eq!(fault.access, None);
        assert_eq!(fault.permission_denied, None);
    }

    #[test]
    fn amd_vi_fault_decoder_rejects_other_event_formats() {
        for (requester, flags) in [
            (0x4019_u32, 0x3010_0007_u32), // another event code
            (0x4019, 0x2018_0007),         // interrupt request
            (0x4019, 0x2110_0007),         // translation request
            (0x4019, 0x2011_0007),         // guest PASID address
            (0x1_4019, 0x2010_0007),       // PASID bits in a legacy record
            (0x4019, 0x2210_0007),         // reserved flag
        ] {
            let mut event = [0; 16];
            event[..4].copy_from_slice(&requester.to_le_bytes());
            event[4..8].copy_from_slice(&flags.to_le_bytes());
            assert_eq!(
                AmdViDmaFault::from_event(2, &event),
                Err(IommuError::InvalidEventRecord)
            );
        }
    }

    #[test]
    fn amd_vi_permission_evidence_requires_one_matching_present_record() {
        let mut event = [0; 16];
        event[..4].copy_from_slice(&0x4019_u32.to_le_bytes());
        event[8..].copy_from_slice(&0x8_0010_u64.to_le_bytes());

        event[4..8].copy_from_slice(&0x2070_0007_u32.to_le_bytes());
        let exact = AmdViDmaFault::from_event(2, &event).unwrap();
        assert!(exact.proves_permission_denial(DEVICE, 7, 0x8_0010, DmaAccess::DeviceWrite));
        assert!(!exact.proves_permission_denial(DEVICE, 7, 0x8_0010, DmaAccess::DeviceRead));
        assert!(!exact.proves_permission_denial(DEVICE, 7, 0x8_0018, DmaAccess::DeviceWrite));
        assert!(!exact.proves_permission_denial(DEVICE, 8, 0x8_0010, DmaAccess::DeviceWrite));
        assert!(!exact.proves_permission_denial(
            PciFunction { segment: 3, ..DEVICE }, 7, 0x8_0010, DmaAccess::DeviceWrite,
        ));
        assert!(!exact.proves_permission_denial(
            PciFunction { function: 2, ..DEVICE }, 7, 0x8_0010, DmaAccess::DeviceWrite,
        ));

        // Omit P or PE while preserving the requester, address and R/W bits.
        for flags in [0x2060_0007_u32, 0x2030_0007] {
            event[4..8].copy_from_slice(&flags.to_le_bytes());
            let incomplete = AmdViDmaFault::from_event(2, &event).unwrap();
            assert!(!incomplete.proves_permission_denial(DEVICE, 7, 0x8_0010, DmaAccess::DeviceWrite));
        }
    }

    #[repr(C, align(4096))]
    struct MockMmio([u8; 8192]);

    const DEVICE: PciFunction = PciFunction {
        segment: 2,
        bus: 0x40,
        device: 3,
        function: 1,
    };

    fn mock_window(backing: &mut MockMmio) -> IommuMmioWindow<'_> {
        // SAFETY: test backing is page-aligned, remains live for the window
        // lifetime, and models an exclusive uncached mapping.
        unsafe {
            IommuMmioWindow::from_mapped(
                NonNull::new(backing.0.as_mut_ptr()).unwrap(),
                0xfed9_0000,
                backing.0.len(),
            )
            .unwrap()
        }
    }

    #[test]
    fn mmio_window_performs_volatile_accesses_only_within_the_mapping() {
        let mut backing = MockMmio([0; 8192]);
        let mut window = mock_window(&mut backing);
        window.write32(VTD_REG_GCMD, 0x1234_5678).unwrap();
        window
            .write64(VTD_REG_RTADDR, 0x1234_5678_9abc_def0)
            .unwrap();
        assert_eq!(window.read32(VTD_REG_GCMD), Ok(0x1234_5678));
        assert_eq!(window.read64(VTD_REG_RTADDR), Ok(0x1234_5678_9abc_def0));
        assert_eq!(window.read32(8192 - 4), Ok(0));
        assert_eq!(window.read32(8192 - 3), Err(IommuError::RegisterOutOfRange),);
        assert_eq!(window.read32(u64::MAX), Err(IommuError::RegisterOutOfRange),);
        assert_eq!(window.read32(2), Err(IommuError::MisalignedRegisterAccess),);
        assert_eq!(
            window.write64(8192 - 4, 0),
            Err(IommuError::RegisterOutOfRange),
        );
    }

    #[test]
    fn mmio_window_keeps_the_physical_base_and_size_it_was_given() {
        let mut backing = MockMmio([0; 8192]);
        let window = mock_window(&mut backing);
        assert_eq!((window.physical_base(), window.mapped_bytes()), (0xfed9_0000, 8192));
    }

    #[test]
    fn mmio_window_rejects_unaligned_and_overflowing_mappings() {
        let mut backing = MockMmio([0; 8192]);
        let base = NonNull::new(backing.0.as_mut_ptr()).unwrap();

        // SAFETY: each call is rejected before retaining the otherwise-valid
        // test mapping; it performs no access to the mock registers.
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(base, 0xfed9_0001, 4096) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(base, 0xfed9_0000, 4095) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(base, 0xffff_ffff_ffff_f000, 8192) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
        let misaligned = NonNull::new(unsafe { base.as_ptr().add(1) }).unwrap();
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(misaligned, 0xfed9_0000, 4096) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
    }

    fn valid_cap() -> (u32, u64, u64) {
        let version = 0x10;
        let cap = (47_u64 << 16) | (1 << 10) | 3;
        let ecap = (1 << 3) | (1 << 4);
        (version, cap, ecap)
    }

    #[test]
    fn vtd_capability_validation_requires_usable_four_level_walk() {
        let (version, cap, ecap) = valid_cap();
        let caps = VtdCapabilities::from_snapshot(0xfed9_0000, 48, version, cap, ecap).unwrap();
        assert_eq!(caps.major_version, 1);
        assert_eq!(caps.minor_version, 0);
        assert_eq!(caps.maximum_guest_address_width, 48);
        // ND=3 means ten domain-id bits, so 1024 domains.
        assert_eq!(caps.domain_count, 1024);
        assert!(caps.interrupt_remapping);
        assert!(caps.extended_interrupt_mode);

        assert_eq!(
            VtdCapabilities::from_snapshot(0, 48, version, cap, ecap),
            Err(IommuError::InvalidRegisterBase),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0001, 48, version, cap, ecap),
            Err(IommuError::InvalidRegisterBase),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 48, 0, cap, ecap),
            Err(IommuError::InvalidRegisterVersion),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 48, version, cap & !(1 << 10), ecap),
            Err(IommuError::UnsupportedGuestWidth),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 48, version, cap & !(1 << 16), ecap),
            Err(IommuError::UnsupportedGuestWidth),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 47, version, cap, ecap),
            Err(IommuError::UnsupportedGuestWidth),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xffff_ffff_ffff_f000, 48, version, cap, ecap),
            Err(IommuError::InvalidRegisterBase),
        );
    }

    #[test]
    fn amd_vi_metadata_requires_a_complete_bounded_register_window() {
        assert_eq!(
            AmdViCapabilities::from_snapshot(0xfed8_0000, 48, 2, 0x20, 0xfeed_beef,),
            Ok(AmdViCapabilities {
                register_base: 0xfed8_0000,
                segment: 2,
                major_version: 2,
                minor_version: 0,
                extended_features: 0xfeed_beef,
            }),
        );
        assert_eq!(
            AmdViCapabilities::from_snapshot(0xfed8_0000, 48, 2, 0, 0),
            Err(IommuError::InvalidRegisterVersion),
        );
        assert_eq!(
            AmdViCapabilities::from_snapshot(0xffff_ffff_ffff_f000, 48, 0, 0x10, 0),
            Err(IommuError::InvalidRegisterBase),
        );
    }

    #[test]
    fn amd_vi_device_table_encodes_exact_segment_bound_translation_entries() {
        let amd_device = PciFunction {
            segment: 2,
            bus: 0,
            device: 3,
            function: 1,
        };
        let permissions = DmaPermissions {
            device_read: true,
            device_write: false,
        };
        let mut table_page = IommuTablePage::zeroed();
        let mut table =
            AmdViDeviceTable::new(core::slice::from_mut(&mut table_page), &[0x20_000], 2, 48)
                .unwrap();
        assert_eq!(table.physical_address(), 0x20_000);
        assert_eq!(table.register_value(), 0x20_000);
        table
            .install_translation(amd_device, 17, 0x30_000, permissions)
            .unwrap();
        assert!(table.contains_translation(amd_device, 17, 0x30_000, permissions));
        let entry = 25 * 4;
        assert_eq!(
            table.pages[0].entries[entry],
            0x30_000
                | AMDVI_DTE_VALID
                | AMDVI_DTE_TRANSLATION_VALID
                | AMDVI_DTE_MODE_4_LEVEL
                | AMDVI_DTE_READ
        );
        assert_eq!(table.pages[0].entries[entry + 1], 17);
        assert_eq!(table.pages[0].entries[entry + 2], 0);
        assert_eq!(table.pages[0].entries[entry + 3], 0);
        // Audit readback refuses any field drift, including reserved
        // words and a permission bit the install never granted.
        table.pages[0].entries[entry + 2] = 1;
        assert!(!table.contains_translation(amd_device, 17, 0x30_000, permissions));
        table.pages[0].entries[entry + 2] = 0;
        table.pages[0].entries[entry] ^= AMDVI_DTE_WRITE;
        assert!(!table.contains_translation(amd_device, 17, 0x30_000, permissions));
        table.pages[0].entries[entry] ^= AMDVI_DTE_WRITE;
        assert!(table.contains_translation(amd_device, 17, 0x30_000, permissions));
        assert!(!table.contains_translation(amd_device, 18, 0x30_000, permissions));
        assert!(!table.contains_translation(amd_device, 17, 0x30_001, permissions));
        // Installer preconditions are mirrored: a wrong-segment or
        // non-canonical device must not alias this device's slot
        // (dev2/fn9 packs to the same id as dev3/fn1), and a
        // permissionless query never audits true.
        assert!(!table.contains_translation(
            PciFunction {
                segment: 3,
                ..amd_device
            },
            17,
            0x30_000,
            permissions,
        ));
        assert!(!table.contains_translation(
            PciFunction {
                device: 2,
                function: 9,
                ..amd_device
            },
            17,
            0x30_000,
            permissions,
        ));
        assert!(!table.contains_translation(
            PciFunction {
                device: 32,
                ..amd_device
            },
            17,
            0x30_000,
            permissions,
        ));
        let no_permissions = DmaPermissions {
            device_read: false,
            device_write: false,
        };
        assert!(!table.contains_translation(amd_device, 17, 0x30_000, no_permissions));
        table.pages[0].entries[entry] &= !AMDVI_DTE_READ;
        assert!(!table.contains_translation(amd_device, 17, 0x30_000, no_permissions));
        table.pages[0].entries[entry] |= AMDVI_DTE_READ;
        assert!(table.contains_translation(amd_device, 17, 0x30_000, permissions));
        assert_eq!(
            table.install_translation(amd_device, 17, 0x30_000, permissions),
            Err(IommuError::EntryAlreadyPresent),
        );
        assert_eq!(
            table.install_translation(
                PciFunction {
                    segment: 3,
                    ..amd_device
                },
                17,
                0x30_000,
                permissions,
            ),
            Err(IommuError::DeviceMismatch),
        );
        assert_eq!(
            table.install_translation(amd_device, 0, 0x30_000, permissions),
            Err(IommuError::InvalidDomain),
        );
        assert_eq!(
            table.install_translation(
                amd_device,
                18,
                0x30_000,
                DmaPermissions {
                    device_read: false,
                    device_write: false,
                },
            ),
            Err(IommuError::InvalidPermissions),
        );
    }

    #[test]
    fn amd_vi_interrupt_table_is_written_kept_through_attach_and_detach_and_audited() {
        let rw = DmaPermissions { device_read: true, device_write: true };
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        let mut table = AmdViDeviceTable::new(&mut pages, &[0x40_000, 0x41_000], 0, 48).unwrap();
        let edu = PciFunction { segment: 0, bus: 0, device: 3, function: 0 };
        let slot = 0x18 * 4;
        // IV | IntTabLen 8 | root | IntCtl remap, pass bits clear.
        let word2 = 0x50_000 | (2 << 60) | (8 << 1) | 1;

        assert_eq!(table.interrupt_table(edu), None);
        table.set_interrupt_table(edu, 0x50_000, 8).unwrap();
        assert_eq!(table.pages[0].entries[slot..slot + 4], [AMDVI_DTE_BLOCKED, 0, word2, 0]);
        assert_eq!(table.interrupt_table(edu), Some((0x50_000, 8)));
        assert!(table.is_blocked(edu));
        assert_eq!(table.default_deny_audit(), Some(0));
        // Another segment, or a non-canonical function packing to the
        // same slot (device 2, function 8 is id 0x18), reads nothing.
        assert_eq!(table.interrupt_table(PciFunction { segment: 1, ..edu }), None);
        assert_eq!(table.interrupt_table(PciFunction { device: 2, function: 8, ..edu }), None);
        assert_eq!(
            table.set_interrupt_table(PciFunction { device: 2, function: 8, ..edu }, 0x60_000, 0),
            Err(IommuError::InvalidDevice)
        );
        assert_eq!(table.set_interrupt_table(edu, 0x60_000, 8), Err(IommuError::EntryAlreadyPresent));
        assert_eq!(table.pages[0].entries[slot + 2], word2);

        // Attaching keeps the table; so does detaching.
        table.install_translation(edu, 1, 0x30_000, rw).unwrap();
        assert_eq!(table.pages[0].entries[slot + 2], word2);
        assert!(table.contains_translation(edu, 1, 0x30_000, rw));
        assert_eq!(table.interrupt_table(edu), Some((0x50_000, 8)));
        assert_eq!(table.default_deny_audit(), Some(1));
        table.block_translation(edu, 1, 0x30_000).unwrap();
        assert_eq!(table.pages[0].entries[slot..slot + 4], [AMDVI_DTE_BLOCKED, 0, word2, 0]);
        assert!(table.is_blocked(edu));

        // A translated device takes a table too.
        let other = PciFunction { segment: 0, bus: 0, device: 4, function: 0 };
        table.install_translation(other, 2, 0x31_000, rw).unwrap();
        table.set_interrupt_table(other, 0x50_080, 0).unwrap();
        assert_eq!(table.interrupt_table(other), Some((0x50_080, 0)));
        assert_eq!(table.default_deny_audit(), Some(1));

        // Refusals write nothing.
        let fresh = PciFunction { segment: 0, bus: 0, device: 5, function: 0 };
        for (root, len) in [
            (0, 0u8),
            (0x50_040, 0),
            (0x50_000, 10),
            (1 << 48, 0),
            (1 << 51, 0),
        ] {
            assert_eq!(table.set_interrupt_table(fresh, root, len), Err(IommuError::InvalidPage));
        }
        assert_eq!(
            table.set_interrupt_table(PciFunction { segment: 1, ..fresh }, 0x50_000, 0),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(
            table.set_interrupt_table(PciFunction { bus: 1, ..fresh }, 0x50_000, 0),
            Err(IommuError::InvalidDevice)
        );
        table.overwrite_entry_for_test(fresh, [AMDVI_DTE_BLOCKED, 0, 0, 5]);
        assert_eq!(table.set_interrupt_table(fresh, 0x50_000, 0), Err(IommuError::CorruptTable));
        assert_eq!(table.interrupt_table(fresh), None);
        table.overwrite_entry_for_test(fresh, [AMDVI_DTE_BLOCKED, 0, 0, 0]);
        assert!(table.is_blocked(fresh));
        assert_eq!(table.default_deny_audit(), Some(1));

        // Any other word 2 is foreign: pass-through IntCtl, abort,
        // a pass bit, IV without the rest, a QEMU-reserved bit, a
        // length past 9, an unaligned or out-of-width root, or a
        // table with IV clear.
        let base = 0x50_000 | (2 << 60) | 1;
        for foreign in [
            0x50_000 | (1 << 60) | 1,
            0x50_000 | 1,
            base | (1 << 56),
            base | (1 << 63),
            1,
            base | (1 << 52),
            base | (10 << 1),
            (0x50_040 | (2 << 60) | 1),
            ((1 << 49) | (2 << 60) | 1),
            base & !1,
        ] {
            table.overwrite_entry_for_test(fresh, [AMDVI_DTE_BLOCKED, 0, foreign, 0]);
            assert!(!table.is_blocked(fresh), "{foreign:#x}");
            assert_eq!(table.default_deny_audit(), None, "{foreign:#x}");
            assert_eq!(table.interrupt_table(fresh), None, "{foreign:#x}");
            assert_eq!(
                table.install_translation(fresh, 3, 0x32_000, rw),
                Err(IommuError::EntryAlreadyPresent),
                "{foreign:#x}"
            );
        }
        table.overwrite_entry_for_test(fresh, [AMDVI_DTE_BLOCKED, 0, 0, 0]);
        // The same foreign word under an installed translation.
        table.pages[0].entries[0x20 * 4 + 2] = base | (1 << 56);
        assert!(!table.contains_translation(other, 2, 0x31_000, rw));
        assert_eq!(table.default_deny_audit(), None);
        table.pages[0].entries[0x20 * 4 + 2] = 0x50_080 | (2 << 60) | 1;
        assert_eq!(table.default_deny_audit(), Some(1));

        // Clearing names the table it clears.
        assert_eq!(table.clear_interrupt_table(edu, 0x60_000), Err(IommuError::MappingMismatch));
        assert_eq!(table.clear_interrupt_table(fresh, 0x50_000), Err(IommuError::MappingMismatch));
        table.clear_interrupt_table(edu, 0x50_000).unwrap();
        assert_eq!(table.pages[0].entries[slot..slot + 4], [AMDVI_DTE_BLOCKED, 0, 0, 0]);
        assert_eq!(table.interrupt_table(edu), None);
        assert_eq!(table.clear_interrupt_table(edu, 0x50_000), Err(IommuError::MappingMismatch));
    }

    #[test]
    fn amd_vi_blocking_interrupt_table_covers_every_entry_but_the_exempt() {
        let rw = DmaPermissions { device_read: true, device_write: true };
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        let mut table = AmdViDeviceTable::new(&mut pages, &[0x40_000, 0x41_000], 0, 48).unwrap();
        let blocking = 0x70_000;
        let own = 0x50_000;
        let word2 = blocking | (2 << 60) | (9 << 1) | 1;
        let edu = PciFunction { segment: 0, bus: 0, device: 3, function: 0 };
        let ioapic = PciFunction { segment: 0, bus: 0, device: 0x14, function: 0 };
        let edu_slot = 0x18 * 4;
        table.install_translation(edu, 1, 0x30_000, rw).unwrap();

        // Refusals write nothing.
        let untouched = |table: &AmdViDeviceTable<'_>| {
            table.pages.iter().all(|page| page.entries.chunks_exact(4).all(|entry| entry[2] == 0))
        };
        assert_eq!(table.block_interrupts(blocking, &[0x100]), Err(IommuError::InvalidDevice));
        assert_eq!(table.block_interrupts(0x40_000, &[0xa0]), Err(IommuError::InvalidPage));
        assert_eq!(table.block_interrupts(0x41_080, &[0xa0]), Err(IommuError::InvalidPage));
        assert_eq!(table.block_interrupts(0x70_040, &[0xa0]), Err(IommuError::InvalidPage));
        assert_eq!(table.block_interrupts(1 << 48, &[0xa0]), Err(IommuError::InvalidPage));
        assert!(untouched(&table));
        table.set_interrupt_table(ioapic, own, 0).unwrap();
        assert_eq!(table.block_interrupts(blocking, &[0xa0]), Err(IommuError::EntryAlreadyPresent));
        table.clear_interrupt_table(ioapic, own).unwrap();
        let foreign = PciFunction { segment: 0, bus: 0, device: 31, function: 7 };
        table.overwrite_entry_for_test(foreign, [AMDVI_DTE_BLOCKED, 0, 0, 1]);
        assert_eq!(table.block_interrupts(blocking, &[0xa0]), Err(IommuError::CorruptTable));
        assert!(untouched(&table));
        table.overwrite_entry_for_test(foreign, [AMDVI_DTE_BLOCKED, 0, 0, 0]);

        // Every covered entry but 00:14.0 takes the table, the
        // installed translation included; nothing else changes.
        assert_eq!(table.block_interrupts(blocking, &[0xa0]), Ok(255));
        assert_eq!(table.pages[0].entries[edu_slot..edu_slot + 4][2], word2);
        assert!(table.contains_translation(edu, 1, 0x30_000, rw));
        assert_eq!(table.pages[1].entries[32 * 4..32 * 4 + 4], [AMDVI_DTE_BLOCKED, 0, 0, 0]);
        assert!(table.interrupts_untranslated(ioapic));
        assert!(!table.interrupts_untranslated(edu));
        assert_eq!(table.pages[1].entries[127 * 4 + 2], word2);
        assert_eq!(table.interrupt_table(foreign), Some((blocking, 9)));
        assert_eq!(table.default_deny_audit(), Some(1));
        assert_eq!(
            table.interrupt_audit(blocking),
            Some(AmdViInterruptAudit { blocking: 255, own: 0, untranslated: 1 })
        );
        // A second pass finds tables present and writes nothing.
        assert_eq!(table.block_interrupts(0x71_000, &[]), Err(IommuError::EntryAlreadyPresent));
        assert_eq!(table.pages[0].entries[edu_slot + 2], word2);

        // Move the EDU to its own table and back in one store each.
        assert_eq!(table.replace_interrupt_table(edu, own, 0x60_000, 8), Err(IommuError::MappingMismatch));
        assert_eq!(table.replace_interrupt_table(edu, blocking, blocking, 9), Err(IommuError::MappingMismatch));
        assert_eq!(table.replace_interrupt_table(ioapic, 0, own, 8), Err(IommuError::MappingMismatch));
        assert_eq!(
            table.replace_interrupt_table(edu, blocking, 0x50_040, 8),
            Err(IommuError::InvalidPage)
        );
        assert_eq!(
            table.replace_interrupt_table(PciFunction { segment: 1, ..edu }, blocking, own, 8),
            Err(IommuError::DeviceMismatch)
        );
        assert_eq!(table.pages[0].entries[edu_slot + 2], word2);
        table.replace_interrupt_table(edu, blocking, own, 8).unwrap();
        assert_eq!(table.interrupt_table(edu), Some((own, 8)));
        assert_eq!(
            table.interrupt_audit(blocking),
            Some(AmdViInterruptAudit { blocking: 254, own: 1, untranslated: 1 })
        );
        table.replace_interrupt_table(edu, own, blocking, 9).unwrap();
        assert_eq!(table.pages[0].entries[edu_slot + 2], word2);
        assert_eq!(
            table.interrupt_audit(blocking),
            Some(AmdViInterruptAudit { blocking: 255, own: 0, untranslated: 1 })
        );
        // Detaching keeps the blocking table.
        table.block_translation(edu, 1, 0x30_000).unwrap();
        assert_eq!(table.pages[0].entries[edu_slot..edu_slot + 4], [AMDVI_DTE_BLOCKED, 0, word2, 0]);

        // The blocking root with any other length, or a foreign entry,
        // fails the audit.
        table.overwrite_entry_for_test(foreign, [AMDVI_DTE_BLOCKED, 0, blocking | (2 << 60) | (8 << 1) | 1, 0]);
        assert_eq!(table.interrupt_audit(blocking), None);
        table.overwrite_entry_for_test(foreign, [AMDVI_DTE_BLOCKED, 0, word2 | (1 << 56), 0]);
        assert_eq!(table.interrupt_audit(blocking), None);
        assert!(!table.interrupts_untranslated(foreign));
        table.overwrite_entry_for_test(foreign, [AMDVI_DTE_BLOCKED, 0, word2, 0]);
        assert!(table.interrupt_audit(blocking).is_some());
        assert!(!table.interrupts_untranslated(PciFunction { segment: 1, ..ioapic }));
    }

    #[test]
    fn amd_vi_device_table_starts_blocking_every_device() {
        let rw = DmaPermissions { device_read: true, device_write: true };
        let read = DmaPermissions { device_read: true, device_write: false };
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        pages[1].entries.fill(u64::MAX);
        let mut table = AmdViDeviceTable::new(&mut pages, &[0x40_000, 0x41_000], 0, 48).unwrap();
        assert_eq!(table.covered_device_ids(), 256);
        // V=1, TV=1, mode 0, no IR/IW, no domain (Linux clear_dte_entry):
        // never the V=0 entry QEMU passes through untranslated.
        assert!(table.pages.iter().all(|page| page
            .entries
            .chunks_exact(4)
            .all(|entry| entry == [3, 0, 0, 0])));
        assert_eq!(table.default_deny_audit(), Some(0));

        let first = PciFunction { segment: 0, bus: 0, device: 4, function: 0 };
        let second = PciFunction { segment: 0, bus: 0, device: 20, function: 2 };
        table.install_translation(first, 7, 0x60_000, rw).unwrap();
        table.install_translation(second, 9, 0x61_000, read).unwrap();
        assert_eq!(table.default_deny_audit(), Some(2));
        assert_eq!(
            table.install_translation(first, 8, 0x62_000, rw),
            Err(IommuError::EntryAlreadyPresent)
        );
        // A blocked slot (after detach) takes a new translation.
        table.block_translation(first, 7, 0x60_000).unwrap();
        assert!(table.is_blocked(first));
        assert_eq!(table.default_deny_audit(), Some(1));
        table.install_translation(first, 8, 0x62_000, rw).unwrap();
        assert_eq!(table.default_deny_audit(), Some(2));

        // Anything this OS would not write fails the audit, and a slot
        // that is not exactly blocked refuses an install.
        let bystander = PciFunction { segment: 0, bus: 0, device: 5, function: 1 };
        let good = [0x60_000 | 3 | (4 << 9) | (1 << 61) | (1 << 62), 7, 0, 0];
        for words in [
            [0u64, 0, 0, 0],
            [1, 0, 0, 0],
            [2, 0, 0, 0],
            [3, 1, 0, 0],
            [3, 0, 1, 0],
            [3, 0, 0, 1],
            [good[0] & !(3 << 61), 7, 0, 0],
            [good[0], 0, 0, 0],
            [good[0], 0x1_0007, 0, 0],
            [good[0], 7, 1, 0],
            [good[0], 7, 0, 1],
            [good[0] | (1 << 10), 7, 0, 0],
            [good[0] | (1 << 9), 7, 0, 0],
            [good[0] & !2, 7, 0, 0],
            [good[0] & !1, 7, 0, 0],
            [good[0] | (1 << 52), 7, 0, 0],
            [good[0] | 0x100, 7, 0, 0],
        ] {
            table.overwrite_entry_for_test(bystander, words);
            assert_eq!(table.default_deny_audit(), None, "{words:x?}");
            assert_eq!(
                table.install_translation(bystander, 3, 0x63_000, rw),
                Err(IommuError::EntryAlreadyPresent),
                "{words:x?}"
            );
        }
        table.overwrite_entry_for_test(bystander, good);
        assert_eq!(table.default_deny_audit(), Some(3));
    }

    #[test]
    fn amd_vi_device_table_checks_contiguous_size_and_device_bounds() {
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        let table = AmdViDeviceTable::new(&mut pages, &[0x40_000, 0x41_000], 0, 48).unwrap();
        assert_eq!(table.register_value(), 0x40_001);

        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        assert_eq!(
            AmdViDeviceTable::new(&mut pages, &[0x40_000, 0x42_000], 0, 48).err(),
            Some(IommuError::InvalidPage),
        );

        let high_device = PciFunction {
            segment: 0,
            bus: 0,
            device: 31,
            function: 7,
        };
        let mut single_page = IommuTablePage::zeroed();
        let mut table =
            AmdViDeviceTable::new(core::slice::from_mut(&mut single_page), &[0x50_000], 0, 48)
                .unwrap();
        assert_eq!(
            table.install_translation(
                high_device,
                1,
                0x60_000,
                DmaPermissions {
                    device_read: true,
                    device_write: true,
                },
            ),
            Err(IommuError::InvalidDevice),
        );
    }

    #[test]
    fn amd_vi_command_ring_encodes_invalidations_and_completion_with_bounds() {
        let mut page = AmdViCommandPage::zeroed();
        let mut commands = AmdViCommandBuffer::new(&mut page, 0x70_000, 2, 48, 4080).unwrap();
        assert_eq!(commands.physical_address(), 0x70_000);
        assert_eq!(commands.register_value(), 0x0800_0000_0007_0000);
        let length = 1_usize << ((commands.register_value() >> 56) & 0x0f);
        assert_eq!(length * 16, 4096);
        assert_eq!(
            commands.invalidate_device_table_entry(DEVICE, 0),
            Err(IommuError::TableFull),
        );
        assert_eq!(commands.tail(), 4080);

        assert_eq!(commands.invalidate_device_table_entry(DEVICE, 16), Ok(0),);
        assert_eq!(
            commands.page.entries[255].words,
            [AMDVI_COMMAND_INVALIDATE_DEVICE_TABLE | 0x4019, 0,],
        );
        assert_eq!(commands.completion_wait(0x80_008, 0x1234, 32), Ok(16),);
        assert_eq!(
            commands.page.entries[0].words,
            [AMDVI_COMMAND_COMPLETION_WAIT | 0x80_009, 0x1234,],
        );
        assert_eq!(
            commands.completion_wait(0x80_004, 0, 32),
            Err(IommuError::InvalidPage),
        );
        assert_eq!(
            commands.invalidate_device_table_entry(
                PciFunction {
                    segment: 3,
                    ..DEVICE
                },
                32,
            ),
            Err(IommuError::DeviceMismatch),
        );
        assert_eq!(
            AmdViCommandBuffer::new(&mut AmdViCommandPage::zeroed(), 0x70_000, 2, 48, 8).err(),
            Some(IommuError::InvalidPage),
        );
    }

    #[test]
    fn amd_vi_page_invalidation_encodes_domain_address_and_pde() {
        let mut page = AmdViCommandPage::zeroed();
        let mut commands = AmdViCommandBuffer::new(&mut page, 0x70_000, 2, 48, 0).unwrap();
        assert_eq!(commands.invalidate_iommu_page(7, 0x1000, 0), Ok(16));
        assert_eq!(
            commands.page.entries[0].words,
            [(0x3 << 60) | (7 << 32), 0x1000 | 2],
        );
        assert_eq!(commands.invalidate_iommu_domain(7, 0), Ok(32));
        assert_eq!(
            commands.page.entries[1].words,
            [(0x3 << 60) | (7 << 32), 0x7fff_ffff_ffff_f003],
        );
        assert_eq!(
            commands.invalidate_iommu_page(0, 0x1000, 0),
            Err(IommuError::InvalidDomain),
        );
        assert_eq!(
            commands.invalidate_iommu_domain(0, 0),
            Err(IommuError::InvalidDomain),
        );
        for iova in [0x1008, 1 << 52] {
            assert_eq!(
                commands.invalidate_iommu_page(7, iova, 0),
                Err(IommuError::InvalidPage),
            );
        }
        assert_eq!(commands.tail(), 32);
    }

    #[test]
    fn amd_vi_interrupt_table_invalidation_names_the_requester_only() {
        let mut page = AmdViCommandPage::zeroed();
        let mut commands = AmdViCommandBuffer::new(&mut page, 0x70_000, 2, 48, 0).unwrap();
        // 40:03.1 is requester 0x4019; QEMU refuses bits 59:16 or a
        // nonzero second quadword, so nothing else may be set.
        assert_eq!(commands.invalidate_interrupt_table(DEVICE, 0), Ok(16));
        assert_eq!(commands.page.entries[0].words, [(0x5 << 60) | 0x4019, 0]);
        assert_eq!(
            commands.invalidate_interrupt_table(PciFunction { segment: 3, ..DEVICE }, 0),
            Err(IommuError::DeviceMismatch),
        );
        assert_eq!(
            commands.invalidate_interrupt_table(PciFunction { function: 8, ..DEVICE }, 0),
            Err(IommuError::InvalidDevice),
        );
        // A full ring refuses rather than overwriting an unconsumed
        // command: the next slot is the hardware head.
        assert_eq!(
            commands.invalidate_interrupt_table(DEVICE, 32),
            Err(IommuError::TableFull),
        );
        assert_eq!(commands.tail(), 16);
        let mut full = AmdViCommandPage::zeroed();
        let mut full = AmdViCommandBuffer::new(&mut full, 0x70_000, 2, 48, 4080).unwrap();
        assert_eq!(full.invalidate_interrupt_table(DEVICE, 0), Err(IommuError::TableFull));
    }

    fn io_page_fault_record(address: u64, flags: u32) -> [u8; 16] {
        let mut event = [0; 16];
        event[..4].copy_from_slice(&0x4019_u32.to_le_bytes());
        event[4..8].copy_from_slice(&flags.to_le_bytes());
        event[8..].copy_from_slice(&address.to_le_bytes());
        event
    }

    fn next_fault(log: &mut AmdViEventLog<'_>, tail: u64) -> AmdViDmaFault {
        match log.next_event(tail) {
            Ok(Some(AmdViEvent::DmaFault(fault))) => fault,
            other => panic!("expected an I/O page fault, got {other:?}"),
        }
    }

    #[test]
    fn amd_vi_event_log_drains_faults_in_order_and_wraps() {
        let mut page = AmdViEventPage::zeroed();
        page.entries[3] = [0xff; 16];
        let mut log = AmdViEventLog::new(&mut page, 0x90_000, 2, 48).unwrap();
        assert_eq!(
            log.record_for_test(48),
            [0; 16],
            "construction clears stale records"
        );
        assert_eq!(log.physical_address(), 0x90_000);
        assert_eq!(log.register_value(), 0x0800_0000_0009_0000);
        let length = 1_usize << ((log.register_value() >> 56) & 0x0f);
        assert_eq!(length * 16, 4096);

        assert_eq!(log.pending(0), Ok(0));
        assert_eq!(log.next_event(0), Ok(None));

        log.write_record_for_test(0, io_page_fault_record(0x1000, 0x2060_0001));
        log.write_record_for_test(16, io_page_fault_record(0x2000, 0x2070_0001));
        assert_eq!(log.pending(32), Ok(2));
        let first = next_fault(&mut log, 32);
        assert_eq!(
            (first.requester, first.domain_id, first.address),
            (DEVICE, 1, 0x1000)
        );
        assert!(!first.page_present);
        let second = next_fault(&mut log, 32);
        assert_eq!(second.address, 0x2000);
        assert_eq!(second.access, Some(DmaAccess::DeviceWrite));
        assert_eq!(log.next_event(32), Ok(None));
        assert_eq!(log.head(), 32);

        // Drain up to the last slot, then wrap to offset zero.
        log.head = 4080;
        log.write_record_for_test(4080, io_page_fault_record(0x3000, 0x2060_0001));
        log.write_record_for_test(0, io_page_fault_record(0x4000, 0x2060_0001));
        assert_eq!(log.pending(16), Ok(2));
        assert_eq!(next_fault(&mut log, 16).address, 0x3000);
        assert_eq!(log.head(), 0);
        assert_eq!(next_fault(&mut log, 16).address, 0x4000);
        assert_eq!(log.head(), 16);
        assert_eq!(log.pending(16), Ok(0));
    }

    #[test]
    fn amd_vi_event_log_rejects_bad_tails_and_foreign_events() {
        let mut page = AmdViEventPage::zeroed();
        let mut log = AmdViEventLog::new(&mut page, 0x90_000, 2, 48).unwrap();
        for tail in [8_u64, 4096, 1 << 18] {
            assert_eq!(log.pending(tail), Err(IommuError::InvalidEventTail));
            assert_eq!(log.next_record(tail), Err(IommuError::InvalidEventTail));
        }
        assert_eq!(log.head(), 0, "a rejected tail consumes nothing");

        // Records that are not plain I/O page faults are returned raw so a
        // proof can fail on them: ILLEGAL_COMMAND (5), IOTLB_INV_TIMEOUT (7)
        // and a page fault with the translation-request flag set.
        let illegal_command = io_page_fault_record(0x1000, 0x5000_0000);
        let invalidation_timeout = io_page_fault_record(0x2000, 0x7000_0000);
        let translation_request = io_page_fault_record(0x3000, 0x2160_0001);
        log.write_record_for_test(0, illegal_command);
        log.write_record_for_test(16, invalidation_timeout);
        log.write_record_for_test(32, translation_request);
        assert_eq!(
            log.next_event(48),
            Ok(Some(AmdViEvent::Other(illegal_command)))
        );
        assert_eq!(
            log.next_event(48),
            Ok(Some(AmdViEvent::Other(invalidation_timeout))),
        );
        assert_eq!(
            log.next_event(48),
            Ok(Some(AmdViEvent::Other(translation_request))),
        );
        assert_eq!(log.head(), 48);
        assert_eq!(log.next_event(48), Ok(None));

        for (address, width) in [(0, 48), (0x90_008, 48), (0x90_000, 31)] {
            assert!(AmdViEventLog::new(&mut AmdViEventPage::zeroed(), address, 2, width).is_err());
        }
    }

    #[test]
    fn root_and_context_entries_are_segment_bound_and_not_overwritable() {
        let mut root_storage = IommuTablePage::zeroed();
        let mut context_storage = IommuTablePage::zeroed();
        let mut root = VtdRootTable::new(&mut root_storage, 0x1000, 2, 48).unwrap();
        assert_eq!(root.physical_address(), 0x1000);
        assert_eq!(root.segment(), 2);
        let context = VtdContextTable::new(&mut context_storage, 0x2000, 2, 48).unwrap();
        root.install_context_table(DEVICE.bus, &context).unwrap();
        assert!(root.contains_context_table(DEVICE.bus, 0x2000));
        let root_entry = usize::from(DEVICE.bus) * 2;
        assert_eq!(root.page.entries[root_entry], 0x2001);
        assert_eq!(root.page.entries[root_entry + 1], 0);
        assert_eq!(
            root.install_context_table(DEVICE.bus, &context),
            Err(IommuError::EntryAlreadyPresent),
        );

        let mut other_segment_storage = IommuTablePage::zeroed();
        let other_segment =
            VtdContextTable::new(&mut other_segment_storage, 0x4000, 3, 48).unwrap();
        let mut other_root_storage = IommuTablePage::zeroed();
        let mut other_root = VtdRootTable::new(&mut other_root_storage, 0x5000, 2, 48).unwrap();
        assert_eq!(
            other_root.install_context_table(DEVICE.bus, &other_segment),
            Err(IommuError::DeviceMismatch),
        );

        let mut context_storage = IommuTablePage::zeroed();
        let mut context = VtdContextTable::new(&mut context_storage, 0x2000, 2, 48).unwrap();
        context.install_second_level(DEVICE, 7, 0x3000).unwrap();
        assert_eq!(
            context.install_second_level(DEVICE, 8, 0x4000),
            Err(IommuError::EntryAlreadyPresent),
        );
        assert_eq!(
            context.install_second_level(
                PciFunction {
                    segment: 3,
                    ..DEVICE
                },
                9,
                0x5000,
            ),
            Err(IommuError::DeviceMismatch),
        );
    }

    #[test]
    fn context_audit_matches_installed_encoding_and_rejects_tampering() {
        let mut context_storage = IommuTablePage::zeroed();
        let mut context = VtdContextTable::new(&mut context_storage, 0x2000, 2, 48).unwrap();
        // Nothing installed yet: every audit refuses.
        assert!(!context.contains_second_level(DEVICE, 7, 0x3000));
        context.install_second_level(DEVICE, 7, 0x3000).unwrap();
        assert!(context.contains_second_level(DEVICE, 7, 0x3000));
        // Wrong domain, root, device or an unaligned root all refuse;
        // an unaligned root must not alias the installed page address.
        assert!(!context.contains_second_level(DEVICE, 8, 0x3000));
        assert!(!context.contains_second_level(DEVICE, 0, 0x3000));
        assert!(!context.contains_second_level(DEVICE, 7, 0x4000));
        assert!(!context.contains_second_level(DEVICE, 7, 0x3001));
        assert!(!context.contains_second_level(
            PciFunction {
                function: 2,
                ..DEVICE
            },
            7,
            0x3000,
        ));
        assert!(!context.contains_second_level(
            PciFunction {
                segment: 3,
                ..DEVICE
            },
            7,
            0x3000,
        ));
        // Any encoded-field drift refuses: DID, AW, or the address.
        let slot = (usize::from(DEVICE.device) * 8 + usize::from(DEVICE.function)) * 2;
        context.page.entries[slot + 1] ^= 1 << 8;
        assert!(!context.contains_second_level(DEVICE, 7, 0x3000));
        context.page.entries[slot + 1] ^= 1 << 8;
        context.page.entries[slot + 1] ^= 1;
        assert!(!context.contains_second_level(DEVICE, 7, 0x3000));
        context.page.entries[slot + 1] ^= 1;
        assert!(context.contains_second_level(DEVICE, 7, 0x3000));
        context.page.entries[slot] = 0x3000;
        assert!(!context.contains_second_level(DEVICE, 7, 0x3000));
    }

    #[test]
    fn mapping_audit_matches_map_page_and_rejects_tampering() {
        let read_write = DmaPermissions {
            device_read: true,
            device_write: true,
        };
        let read_only = DmaPermissions {
            device_read: true,
            device_write: false,
        };

        // VT-d second-level format.
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::new(DEVICE, &mut frames, &physical, 48).unwrap();
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only));
        tables
            .map_page(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only)
            .unwrap();
        assert!(tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only));
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_000, read_write));
        // Unaligned queries cannot alias the installed leaf through
        // flag bits, and a flipped directory entry refuses the walk.
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_001, 0x8_7654_000, read_only));
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_001, read_only));
        tables.pages[0].entries[0] ^= 1;
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only));
        tables.pages[0].entries[0] ^= 1;
        assert!(tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only));
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_000, 0x9_0000_000, read_only));
        assert!(!tables.contains_mapping(DEVICE, 0x1_2346_000, 0x8_7654_000, read_only));
        assert!(!tables.contains_mapping(
            PciFunction {
                function: 2,
                ..DEVICE
            },
            0x1_2345_000,
            0x8_7654_000,
            read_only,
        ));
        tables
            .unmap_page(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only)
            .unwrap();
        assert!(!tables.contains_mapping(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only));

        // AMD-Vi mode-4 format.
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::with_format(
            DmaTableFormat::AmdViMode4,
            DEVICE,
            &mut frames,
            &physical,
            48,
        )
        .unwrap();
        let iova = 0x80_4020_3000;
        tables
            .map_page(DEVICE, iova, 0x8765_4000, read_write)
            .unwrap();
        assert!(tables.contains_mapping(DEVICE, iova, 0x8765_4000, read_write));
        assert!(!tables.contains_mapping(DEVICE, iova, 0x8765_4000, read_only));
        assert!(!tables.contains_mapping(DEVICE, iova, 0x8765_5000, read_write));
    }

    const EXACT_RO: DmaPermissions = DmaPermissions { device_read: true, device_write: false };
    const EXACT_RW: DmaPermissions = DmaPermissions { device_read: true, device_write: true };
    const EXACT_CLAIMS: [(u64, u64, DmaPermissions); 3] = [
        (0x1_2345_000, 0x8_7654_000, EXACT_RO),
        (0x1_2346_000, 0x8_7655_000, EXACT_RW),
        (0x80_4020_3000, 0x8_7656_000, EXACT_RW),
    ];

    fn exact_tables<'a>(
        format: DmaTableFormat,
        frames: &'a mut [&'a mut IommuTablePage],
        physical: &'a [u64],
    ) -> DmaPageTables<'a> {
        let mut tables = DmaPageTables::with_format(format, DEVICE, frames, physical, 48).unwrap();
        for (iova, target, permissions) in EXACT_CLAIMS {
            tables.map_page(DEVICE, iova, target, permissions).unwrap();
        }
        tables
    }

    #[test]
    fn exact_audit_accepts_only_the_claimed_set() {
        for format in [DmaTableFormat::VtdSecondLevel, DmaTableFormat::AmdViMode4] {
            let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000, 0x14_000, 0x15_000, 0x16_000, 0x17_000];
            let mut pages = [const { IommuTablePage::zeroed() }; 8];
            let mut frames = pages.each_mut();
            let mut tables = exact_tables(format, &mut frames, &physical);
            assert_eq!(tables.installed_exactly(DEVICE, &EXACT_CLAIMS), Ok(()));
            // Claim order does not matter.
            let reversed = [EXACT_CLAIMS[2], EXACT_CLAIMS[0], EXACT_CLAIMS[1]];
            assert_eq!(tables.installed_exactly(DEVICE, &reversed), Ok(()));
            // A claim left out: its leaf is extra.
            for skip in 0..3 {
                let mut fewer = [EXACT_CLAIMS[0]; 2];
                let mut at = 0;
                for (index, claim) in EXACT_CLAIMS.iter().enumerate() {
                    if index != skip {
                        fewer[at] = *claim;
                        at += 1;
                    }
                }
                assert_eq!(tables.installed_exactly(DEVICE, &fewer), Err(IommuError::MappingMismatch));
            }
            // A claim not installed.
            let mut more = [EXACT_CLAIMS[0]; 4];
            more[..3].copy_from_slice(&EXACT_CLAIMS);
            more[3] = (0x1_2347_000, 0x8_7657_000, EXACT_RO);
            assert_eq!(tables.installed_exactly(DEVICE, &more), Err(IommuError::MappingMismatch));
            // Same IOVA, other frame or other permissions.
            let mut other = EXACT_CLAIMS;
            other[1].1 = 0x8_7660_000;
            assert_eq!(tables.installed_exactly(DEVICE, &other), Err(IommuError::MappingMismatch));
            let mut other = EXACT_CLAIMS;
            other[0].2 = EXACT_RW;
            assert_eq!(tables.installed_exactly(DEVICE, &other), Err(IommuError::MappingMismatch));
            let mut other = EXACT_CLAIMS;
            other[1].2 = EXACT_RO;
            assert_eq!(tables.installed_exactly(DEVICE, &other), Err(IommuError::MappingMismatch));
            // Two claims for one IOVA.
            let duplicate = [EXACT_CLAIMS[0], EXACT_CLAIMS[1], EXACT_CLAIMS[2], EXACT_CLAIMS[0]];
            assert_eq!(tables.installed_exactly(DEVICE, &duplicate), Err(IommuError::MappingMismatch));
            // An invalid claim refuses before the walk.
            let mut invalid = EXACT_CLAIMS;
            invalid[2].0 |= 1;
            assert_eq!(tables.installed_exactly(DEVICE, &invalid), Err(IommuError::InvalidPage));
            let none = DmaPermissions { device_read: false, device_write: false };
            let mut invalid = EXACT_CLAIMS;
            invalid[2].2 = none;
            assert_eq!(tables.installed_exactly(DEVICE, &invalid), Err(IommuError::InvalidPermissions));
            // Another device.
            let other_device = PciFunction { function: 2, ..DEVICE };
            assert_eq!(
                tables.installed_exactly(other_device, &EXACT_CLAIMS),
                Err(IommuError::DeviceMismatch),
            );
            assert_eq!(tables.installed_exactly(other_device, &[]), Err(IommuError::DeviceMismatch));
            // Once a leaf is cleared, its directories may stay.
            tables.unmap_page(DEVICE, EXACT_CLAIMS[2].0, EXACT_CLAIMS[2].1, EXACT_CLAIMS[2].2).unwrap();
            assert_eq!(tables.installed_exactly(DEVICE, &EXACT_CLAIMS[..2]), Ok(()));
            assert_eq!(tables.installed_exactly(DEVICE, &EXACT_CLAIMS), Err(IommuError::MappingMismatch));
            for (iova, target, permissions) in &EXACT_CLAIMS[..2] {
                tables.unmap_page(DEVICE, *iova, *target, *permissions).unwrap();
            }
            assert_eq!(tables.installed_exactly(DEVICE, &[]), Ok(()));
            assert_eq!(tables.installed_exactly(DEVICE, &EXACT_CLAIMS[..1]), Err(IommuError::MappingMismatch));
        }
    }

    /// Direct map at `offset`; holds exactly the frames in `held`.
    struct FakeFrames<'a> {
        offset: u64,
        held: &'a [u64],
    }

    impl TableFrameOracle for FakeFrames<'_> {
        fn backs(&self, virtual_address: u64, physical: u64) -> bool {
            self.held.contains(&physical)
                && self.offset.checked_add(physical) == Some(virtual_address)
        }
    }

    /// The direct-map offset the frame-identity tests use; every page
    /// object sits at `FRAME_OFFSET + physical`.
    const FRAME_OFFSET: u64 = 0x1000;

    fn physical_of(page: *const IommuTablePage) -> u64 {
        page as u64 - FRAME_OFFSET
    }

    #[test]
    fn single_page_tables_are_identified_only_with_their_own_held_frame() {
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        let physical = [physical_of(&pages[0]), physical_of(&pages[1])];
        let [root_page, context_page] = pages.each_mut();
        let root = VtdRootTable::new(root_page, physical[0], 0, 48).unwrap();
        let context = VtdContextTable::new(context_page, physical[1], 0, 48).unwrap();
        let held = FakeFrames { offset: FRAME_OFFSET, held: &physical };
        assert!(root.frames_identified(&held));
        assert!(context.frames_identified(&held));
        // The allocator does not hold the frame.
        let unheld = FakeFrames { offset: FRAME_OFFSET, held: &physical[1..] };
        assert!(!root.frames_identified(&unheld));
        assert!(context.frames_identified(&unheld));
        // Another direct map: the objects are not at offset + physical.
        for offset in [0, FRAME_OFFSET + 0x1000, u64::MAX] {
            let moved = FakeFrames { offset, held: &physical };
            assert!(!root.frames_identified(&moved));
            assert!(!context.frames_identified(&moved));
        }
        // A table claiming another held frame (here its neighbour's).
        let mut stray = IommuTablePage::zeroed();
        let liar = VtdRootTable::new(&mut stray, physical[1], 0, 48).unwrap();
        assert!(!liar.frames_identified(&held));
    }

    #[test]
    fn multi_page_tables_are_identified_page_by_page() {
        let mut pages = [const { IommuTablePage::zeroed() }; 3];
        let physical = [
            physical_of(&pages[0]),
            physical_of(&pages[1]),
            physical_of(&pages[2]),
        ];
        let held = FakeFrames { offset: FRAME_OFFSET, held: &physical };
        {
            // DMA page tables: every page, used or not.
            let mut frames = pages.each_mut();
            let tables = DmaPageTables::new(DEVICE, &mut frames, &physical, 48).unwrap();
            assert!(tables.frames_identified(&held));
            for index in 0..3 {
                let mut rest = physical;
                rest[index] = 0;
                let held_but_one = FakeFrames { offset: FRAME_OFFSET, held: &rest };
                assert!(!tables.frames_identified(&held_but_one));
            }
        }
        {
            // Two pages presented with their physical addresses swapped.
            let swapped = [physical[1], physical[0], physical[2]];
            let mut frames = pages.each_mut();
            let tables = DmaPageTables::new(DEVICE, &mut frames, &swapped, 48).unwrap();
            assert!(!tables.frames_identified(&held));
        }
        // AMD-Vi device table: contiguous pages, each identified.
        let device_table = AmdViDeviceTable::new(&mut pages[..2], &physical[..2], 0, 48).unwrap();
        assert!(device_table.frames_identified(&held));
        let first_only = FakeFrames { offset: FRAME_OFFSET, held: &physical[..1] };
        assert!(!device_table.frames_identified(&first_only));
        let moved = FakeFrames { offset: 0, held: &physical };
        assert!(!device_table.frames_identified(&moved));
    }

    /// Table pages from a fixed pool; records every release.
    struct PoolSource {
        pool: Vec<Box<IommuTablePage>>,
        next: usize,
        /// Physical address handed out with each pool page.
        addresses: Vec<u64>,
        held: Vec<u64>,
        released: Vec<u64>,
        /// Hand out the first page object again in place of the second.
        alias_second: bool,
    }

    impl PoolSource {
        fn new(count: usize) -> Self {
            Self {
                pool: (0..count).map(|_| Box::new(IommuTablePage::zeroed())).collect(),
                next: 0,
                addresses: (0..count as u64).map(|index| 0x40_000 + index * 0x1000).collect(),
                held: Vec::new(),
                released: Vec::new(),
                alias_second: false,
            }
        }
    }

    // SAFETY: each boxed page is handed out once and never touched by
    // the pool again until released.
    unsafe impl TablePageSource for PoolSource {
        fn allocate(&mut self) -> Option<(NonNull<IommuTablePage>, u64)> {
            let slot = if self.alias_second && self.next == 1 { 0 } else { self.next };
            if self.next >= self.pool.len() {
                return None;
            }
            let page = &mut self.pool[slot];
            page.entries[7] = 0xdead_beef; // dirty: acquire must zero it
            let taken = (NonNull::from(&mut **page), self.addresses[self.next]);
            self.held.push(taken.1);
            self.next += 1;
            Some(taken)
        }
        fn release(&mut self, physical: u64) -> bool {
            let Some(index) = self.held.iter().position(|&held| held == physical) else {
                return false;
            };
            self.held.remove(index);
            self.released.push(physical);
            true
        }
    }

    fn pin_target(domain_id: u16) -> DetachTarget {
        DetachTarget::host_test_fixture(
            0xfed9_0000,
            IommuFamily::IntelVtd,
            PciDevice { segment: 0, bus: 0, device: 2, function: 0 },
            domain_id,
        )
    }

    #[test]
    fn pinned_frames_go_back_only_with_their_own_domains_receipt() {
        let mut source = PoolSource::new(4);
        let mut frames = PinnedTableFrames::<4>::acquire(&mut source, pin_target(1)).unwrap();
        assert_eq!(frames.physical(), &[0x40_000, 0x41_000, 0x42_000, 0x43_000]);
        assert_eq!(frames.target(), pin_target(1));
        // Zeroed on acquire, usable as tables, and the tables see them.
        let physical = *frames.physical();
        {
            let mut pages = frames.pages_mut();
            assert_eq!(pages.physical(), &physical);
            assert_eq!(pages.target(), pin_target(1));
            assert!(pages.pages().iter().all(|page| page.entries.iter().all(|&entry| entry == 0)));
            let mut tables =
                DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, DEVICE, &mut pages, 48).unwrap();
            tables.map_page(DEVICE, 0x2000, 0x8_0000, DmaPermissions { device_read: true, device_write: false }).unwrap();
            assert_eq!(tables.root_address(), 0x40_000);
            // ADR-0171: tables over the set carry the set's domain.
            assert_eq!(tables.pinned_for(), Some(pin_target(1)));
        }
        assert_ne!(frames.pages_mut().pages()[0].entries, [0; 512]);
        assert_eq!(
            frames.page_addresses().map(|address| address & (PAGE_SIZE - 1)),
            [0; 4]
        );
        // Another domain's receipt, or the same id on another device or
        // unit, gives the set back untouched and frees nothing.
        let other_device = DetachTarget::host_test_fixture(
            0xfed9_0000,
            IommuFamily::IntelVtd,
            PciDevice { segment: 0, bus: 0, device: 3, function: 0 },
            1,
        );
        let other_unit = DetachTarget::host_test_fixture(
            0xfed9_1000,
            IommuFamily::IntelVtd,
            PciDevice { segment: 0, bus: 0, device: 2, function: 0 },
            1,
        );
        let mut frames = frames;
        for target in [pin_target(2), other_device, other_unit] {
            frames = frames
                .release(&mut source, &DomainIdReleased::host_test_fixture(target))
                .unwrap_err();
            assert!(source.released.is_empty());
        }
        // Its own receipt returns every frame, once.
        assert!(matches!(
            frames.release(&mut source, &DomainIdReleased::host_test_fixture(pin_target(1))),
            Ok(4)
        ));
        assert_eq!(source.released, [0x40_000, 0x41_000, 0x42_000, 0x43_000]);
        assert!(source.held.is_empty());
    }

    #[test]
    fn pinned_frames_dropped_without_a_receipt_stay_out_of_the_allocator() {
        let mut source = PoolSource::new(2);
        drop(PinnedTableFrames::<2>::acquire(&mut source, pin_target(1)).unwrap());
        assert!(source.released.is_empty());
        assert_eq!(source.held, [0x40_000, 0x41_000]);
    }

    #[test]
    fn pinned_frames_acquire_all_or_nothing() {
        // A short source: the pages already taken go straight back.
        let mut source = PoolSource::new(3);
        assert!(matches!(
            PinnedTableFrames::<4>::acquire(&mut source, pin_target(1)),
            Err(IommuError::TableFull)
        ));
        assert_eq!(source.released, [0x40_000, 0x41_000, 0x42_000]);
        assert!(source.held.is_empty());
        // No frames at all.
        let mut source = PoolSource::new(1);
        assert!(matches!(
            PinnedTableFrames::<0>::acquire(&mut source, pin_target(1)),
            Err(IommuError::InvalidPage)
        ));
        assert_eq!(source.next, 0);
        // A source repeating a frame, or handing out one that is not a
        // page: the earlier pages go back, the bad one is not freed.
        for bad in [0x40_000, 0x41_800, 0] {
            let mut source = PoolSource::new(3);
            source.addresses[1] = bad;
            assert!(matches!(
                PinnedTableFrames::<3>::acquire(&mut source, pin_target(1)),
                Err(IommuError::InvalidPage)
            ));
            assert_eq!(source.released, [0x40_000], "{bad:#x}");
            assert_eq!(source.next, 2);
        }
        // A source handing out one page object under two frames.
        let mut source = PoolSource::new(3);
        source.alias_second = true;
        assert!(matches!(
            PinnedTableFrames::<3>::acquire(&mut source, pin_target(1)),
            Err(IommuError::InvalidPage)
        ));
        assert_eq!(source.released, [0x40_000]);
    }

    #[test]
    fn page_tables_refuse_more_pages_than_the_audit_can_track() {
        let count = MAX_DMA_TABLE_PAGES + 1;
        let mut pages: Vec<IommuTablePage> = (0..count).map(|_| IommuTablePage::zeroed()).collect();
        let physical: Vec<u64> = (0..count as u64).map(|index| 0x100_000 + index * 0x1000).collect();
        {
            let mut frames: Vec<&mut IommuTablePage> = pages.iter_mut().collect();
            assert!(matches!(
                DmaPageTables::new(DEVICE, &mut frames, &physical, 48),
                Err(IommuError::TableFull)
            ));
        }
        let mut frames: Vec<&mut IommuTablePage> = pages.iter_mut().take(MAX_DMA_TABLE_PAGES).collect();
        assert!(DmaPageTables::new(DEVICE, &mut frames, &physical[..MAX_DMA_TABLE_PAGES], 48).is_ok());
    }

    #[test]
    fn exact_audit_refuses_tampered_structure() {
        for format in [DmaTableFormat::VtdSecondLevel, DmaTableFormat::AmdViMode4] {
            let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000, 0x14_000, 0x15_000, 0x16_000, 0x17_000];
            let mut pages = [const { IommuTablePage::zeroed() }; 8];
            let mut frames = pages.each_mut();
            let mut tables = exact_tables(format, &mut frames, &physical);
            // EXACT_CLAIMS[0] and [1] share one leaf table; walk to it.
            let leaf_table = {
                let mut table = 0;
                let indices = DmaPageTables::indices(EXACT_CLAIMS[0].0);
                for (depth, index) in indices[..3].iter().enumerate() {
                    table = tables.next_table(tables.pages[table].entries[*index], depth).unwrap().unwrap();
                }
                table
            };
            let leaf_index = DmaPageTables::indices(EXACT_CLAIMS[0].0)[3];
            let check = |tables: &mut DmaPageTables<'_>, table: usize, entry: usize, value: u64, want: IommuError| {
                let saved = tables.pages[table].entries[entry];
                tables.pages[table].entries[entry] = value;
                assert_eq!(tables.installed_exactly(DEVICE, &EXACT_CLAIMS), Err(want), "{format:?} {table} {entry} {value:#x}");
                tables.pages[table].entries[entry] = saved;
                assert_eq!(tables.installed_exactly(DEVICE, &EXACT_CLAIMS), Ok(()));
            };
            let claimed_leaf = tables.pages[leaf_table].entries[leaf_index];
            // An unclaimed leaf beside the claimed ones, copied from one.
            check(&mut tables, leaf_table, leaf_index + 7, claimed_leaf, IommuError::MappingMismatch);
            // An extra bit on a claimed leaf.
            check(&mut tables, leaf_table, leaf_index, claimed_leaf | 1 << 11, IommuError::MappingMismatch);
            // A leaf that is not present but not zero.
            check(&mut tables, leaf_table, leaf_index, claimed_leaf & ADDRESS_MASK, IommuError::MappingMismatch);
            // The same, where no claim is: `map_page` would call it corrupt.
            check(&mut tables, leaf_table, leaf_index + 7, claimed_leaf & ADDRESS_MASK, IommuError::MappingMismatch);
            let root_entry = tables.pages[0].entries[0];
            // The first subtree reached a second time from the root.
            check(&mut tables, 0, 5, root_entry, IommuError::CorruptTable);
            // A directory back to the root.
            check(&mut tables, 0, 5, format.directory(physical[0], 0), IommuError::CorruptTable);
            // A directory to a page of the set that is not in use yet.
            check(&mut tables, 0, 5, format.directory(physical[7], 0), IommuError::ForeignTable);
            // A directory to a page outside the set.
            check(&mut tables, 0, 5, format.directory(0x40_000, 0), IommuError::ForeignTable);
            // A non-canonical directory entry.
            check(&mut tables, 0, 0, root_entry ^ (1 << 11), IommuError::CorruptTable);
            check(&mut tables, 0, 0, root_entry & ADDRESS_MASK, IommuError::CorruptTable);
            // A directory where a leaf table's own directory should be.
            let middle = tables.next_table(root_entry, 0).unwrap().unwrap();
            let middle_index = DmaPageTables::indices(EXACT_CLAIMS[0].0)[1];
            let middle_entry = tables.pages[middle].entries[middle_index];
            check(&mut tables, middle, middle_index + 1, middle_entry, IommuError::CorruptTable);
        }
    }

    #[test]
    fn page_tables_enforce_device_permissions_and_preserve_iova_offsets() {
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::new(DEVICE, &mut frames, &physical, 48).unwrap();
        assert_eq!(tables.device(), DEVICE);
        assert_eq!(tables.root_address(), physical[0]);
        let read_only = DmaPermissions {
            device_read: true,
            device_write: false,
        };
        tables
            .map_page(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only)
            .unwrap();
        assert_eq!(
            tables
                .translate_for_test(DEVICE, 0x1_2345_abc, DmaAccess::DeviceRead)
                .unwrap(),
            Some(0x8_7654_abc),
        );
        assert_eq!(
            tables.translate_for_test(DEVICE, 0x1_2345_000, DmaAccess::DeviceWrite),
            Ok(None),
        );
        assert_eq!(
            tables.translate_for_test(
                PciFunction {
                    function: 2,
                    ..DEVICE
                },
                0x1_2345_000,
                DmaAccess::DeviceRead,
            ),
            Err(IommuError::DeviceMismatch),
        );
        assert_eq!(
            tables.map_page(DEVICE, 0x1_2345_000, 0xa_0000, read_only),
            Err(IommuError::EntryAlreadyPresent),
        );
    }

    #[test]
    fn amd_vi_page_tables_use_mode_4_encoding_and_revoke_exactly() {
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::with_format(
            DmaTableFormat::AmdViMode4,
            DEVICE,
            &mut frames,
            &physical,
            48,
        )
        .unwrap();
        let write_only = DmaPermissions {
            device_read: false,
            device_write: true,
        };
        // Indices 1, 1, 1 and 3 at levels 4 to 1.
        let iova = 0x80_4020_3000;
        tables
            .map_page(DEVICE, iova, 0x8765_4000, write_only)
            .unwrap();
        // PR, NextLevel 3/2/1 and IR+IW on every directory; the leaf has
        // NextLevel 0, PR and only IW.
        assert_eq!(tables.pages[0].entries[1], 0x6000_0000_0001_1601);
        assert_eq!(tables.pages[1].entries[1], 0x6000_0000_0001_2401);
        assert_eq!(tables.pages[2].entries[1], 0x6000_0000_0001_3201);
        assert_eq!(tables.pages[3].entries[3], 0x4000_0000_8765_4001);
        assert_eq!(
            tables.translate_for_test(DEVICE, iova + 0x123, DmaAccess::DeviceWrite),
            Ok(Some(0x8765_4123)),
        );
        assert_eq!(
            tables.translate_for_test(DEVICE, iova, DmaAccess::DeviceRead),
            Ok(None),
        );
        assert_eq!(
            tables.map_page(DEVICE, iova, 0x9000_0000, write_only),
            Err(IommuError::EntryAlreadyPresent),
        );

        let read_write = DmaPermissions {
            device_read: true,
            device_write: true,
        };
        assert_eq!(
            tables.unmap_page(DEVICE, iova, 0x8765_4000, read_write),
            Err(IommuError::MappingMismatch),
        );
        tables
            .unmap_page(DEVICE, iova, 0x8765_4000, write_only)
            .unwrap();
        assert_eq!(tables.pages[3].entries[3], 0);
        assert_eq!(tables.pages[2].entries[1], 0x6000_0000_0001_3201);
        assert_eq!(
            tables.translate_for_test(DEVICE, iova, DmaAccess::DeviceWrite),
            Ok(None),
        );

        // A VT-d style directory is corrupt in an AMD-Vi hierarchy.
        tables.pages[0].entries[2] = 0x11_000 | SL_PERMISSIONS;
        assert_eq!(
            tables.map_page(DEVICE, 2 << 39, 0x8765_4000, write_only),
            Err(IommuError::CorruptTable),
        );
    }

    #[test]
    fn page_table_construction_rejects_bad_frames_and_mapping_permissions() {
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        assert_eq!(
            DmaPageTables::new(DEVICE, &mut pages.each_mut(), &[0x1000, 0x1000], 48).err(),
            Some(IommuError::InvalidPage),
        );

        let mut pages = [const { IommuTablePage::zeroed() }; 1];
        let physical = [0x10_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::new(DEVICE, &mut frames, &physical, 48).unwrap();
        assert_eq!(
            tables.map_page(
                DEVICE,
                0x1000,
                0x20_000,
                DmaPermissions {
                    device_read: false,
                    device_write: false,
                },
            ),
            Err(IommuError::InvalidPermissions),
        );
        assert_eq!(
            tables.map_page(
                DEVICE,
                0x1000,
                0x20_000,
                DmaPermissions {
                    device_read: true,
                    device_write: false,
                },
            ),
            Err(IommuError::TableFull),
        );
        assert_eq!(tables.used_pages, 1);
        assert_eq!(
            DmaPageTables::new(
                PciFunction {
                    device: 32,
                    ..DEVICE
                },
                &mut pages.each_mut(),
                &physical,
                48,
            )
            .err(),
            Some(IommuError::InvalidDevice),
        );
    }

    #[test]
    fn revocation_preserves_exact_vtd_leaf_permissions_and_adjacent_mappings() {
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical_pages = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::new(DEVICE, &mut frames, &physical_pages, 48).unwrap();
        let write_only = DmaPermissions {
            device_read: false,
            device_write: true,
        };
        let read_only = DmaPermissions {
            device_read: true,
            device_write: false,
        };
        tables
            .map_page(DEVICE, 0x1000, 0x20_000, write_only)
            .unwrap();
        tables
            .map_page(DEVICE, 0x2000, 0x21_000, read_only)
            .unwrap();
        assert_eq!(tables.pages[3].entries[1], 0x20_000 | ENTRY_WRITE);
        assert_eq!(
            tables.translate_for_test(DEVICE, 0x1000, DmaAccess::DeviceRead),
            Ok(None)
        );
        assert_eq!(
            tables.translate_for_test(DEVICE, 0x1000, DmaAccess::DeviceWrite),
            Ok(Some(0x20_000))
        );
        assert_eq!(
            tables.map_page(DEVICE, 0x1000, 0x22_000, read_only),
            Err(IommuError::EntryAlreadyPresent)
        );
        assert_eq!(
            tables.unmap_page(DEVICE, 0x1000, 0x21_000, write_only),
            Err(IommuError::MappingMismatch)
        );
        assert_eq!(
            tables.unmap_page(DEVICE, 0x1000, 0x20_000, read_only),
            Err(IommuError::MappingMismatch)
        );
        tables
            .unmap_page(DEVICE, 0x1000, 0x20_000, write_only)
            .unwrap();
        assert_eq!(tables.pages[3].entries[1], 0);
        assert_eq!(tables.pages[3].entries[2], 0x21_000 | ENTRY_READ);
        assert_eq!(tables.used_pages, 4);
        assert_eq!(
            tables.unmap_page(DEVICE, 0x1000, 0x20_000, write_only),
            Err(IommuError::MappingMismatch)
        );
    }

    #[test]
    fn all_intermediate_entries_must_reference_owned_table_frames() {
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::new(DEVICE, &mut frames, &physical, 48).unwrap();
        tables.pages[0].entries[0] = 0x90_000 | ENTRY_PRESENT | ENTRY_READ | ENTRY_WRITE;
        assert_eq!(
            tables.map_page(
                DEVICE,
                0x1000,
                0x20_000,
                DmaPermissions {
                    device_read: true,
                    device_write: true,
                },
            ),
            Err(IommuError::ForeignTable),
        );
    }

    /// Register model of one translating AMD-Vi unit whose command
    /// processor executes INVALIDATE_IOMMU_PAGES and COMPLETION_WAIT
    /// when the tail register is written (ADR-0152). Fault knobs model
    /// a stalled head, a lost completion store and late state changes.
    struct AmdRingFake {
        base: u64,
        bases: [u64; 3],
        control: u64,
        status: u64,
        head: u64,
        tail: u64,
        ring: *const AmdViCommandPage,
        completion: *mut u64,
        completion_phys: u64,
        executes: bool,
        stores_completion: bool,
        head_advances: bool,
        executed: std::vec::Vec<[u64; 2]>,
        writes: usize,
    }

    impl AmdRingFake {
        fn translating(
            base: u64,
            bases: AmdViBasesVerified,
            ring: &AmdViCommandBuffer<'_>,
            completion: &AmdViCompletionWord,
            completion_phys: u64,
        ) -> Self {
            Self {
                base,
                bases: [bases.device_table_base, bases.command_buffer_base, bases.event_log_base],
                control: AMDVI_CONTROL_IOMMU_ENABLE
                    | AMDVI_CONTROL_COMMAND_BUFFER_ENABLE
                    | AMDVI_CONTROL_EVENT_LOG_ENABLE,
                status: AMDVI_STATUS_COMMAND_BUFFER_RUNNING | AMDVI_STATUS_EVENT_LOG_RUNNING,
                head: u64::from(ring.tail()),
                tail: u64::from(ring.tail()),
                ring: &*ring.page as *const AmdViCommandPage,
                completion: completion.as_ptr(),
                completion_phys,
                executes: true,
                stores_completion: true,
                head_advances: true,
                executed: std::vec::Vec::new(),
                writes: 0,
            }
        }

        fn execute(&mut self) {
            let mut at = self.head;
            while at != self.tail {
                // SAFETY: the producer wrote these entries before the tail
                // write that triggered this call; the page outlives the model.
                let words = unsafe { (*self.ring).entries[at as usize / AMDVI_COMMAND_BYTES].words };
                if words[0] >> 60 == AMDVI_COMMAND_COMPLETION_WAIT >> 60
                    && words[0] & 1 != 0
                    && self.stores_completion
                    && words[0] & 0x000f_ffff_ffff_fff8 == self.completion_phys
                {
                    // SAFETY: the completion word outlives the model.
                    unsafe { self.completion.write_volatile(words[1]) };
                }
                self.executed.push(words);
                at = (at + AMDVI_COMMAND_BYTES as u64) % MMIO_PAGE_SIZE as u64;
            }
            if self.head_advances {
                self.head = self.tail;
            }
        }
    }

    impl IommuUnitRegisters for AmdRingFake {
        fn register_base(&self) -> u64 {
            self.base
        }

        fn read32(&mut self, _offset: u64) -> Result<u32, IommuError> {
            Err(IommuError::RegisterOutOfRange)
        }

        fn write32(&mut self, _offset: u64, _value: u32) -> Result<(), IommuError> {
            Err(IommuError::RegisterOutOfRange)
        }

        fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
            match offset {
                AMDVI_REG_DEVICE_TABLE_BASE => Ok(self.bases[0]),
                AMDVI_REG_COMMAND_BUFFER_BASE => Ok(self.bases[1]),
                AMDVI_REG_EVENT_LOG_BASE => Ok(self.bases[2]),
                AMDVI_REG_CONTROL => Ok(self.control),
                AMDVI_REG_STATUS => Ok(self.status),
                AMDVI_REG_COMMAND_BUFFER_HEAD => Ok(self.head),
                AMDVI_REG_COMMAND_BUFFER_TAIL => Ok(self.tail),
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
            self.writes += 1;
            match offset {
                AMDVI_REG_COMMAND_BUFFER_TAIL => {
                    self.tail = value;
                    if self.executes {
                        self.execute();
                    }
                    Ok(())
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }
    }

    const AMD_BASE: u64 = 0xfed8_0000;
    const RING_PHYS: u64 = 0x2000;
    const COMPLETION_PHYS: u64 = 0x5008;

    /// Claim and publish an AMD-Vi unit whose command-buffer base is the
    /// ring's own register value.
    fn amd_owned_with_ring(ring: &AmdViCommandBuffer<'_>) -> (AmdViUnitOwner, AmdViBasesVerified) {
        let unit = declared_amdvi(AMD_BASE);
        let mut owner = claim_amdvi_unit(unit).unwrap();
        let mut publisher = FakeUnitRegisters::amdvi(AMD_BASE, 0, Some(0));
        let bases = publish_and_verify_amdvi_bases(
            &mut owner,
            &mut publisher,
            unit,
            0x1000,
            ring.register_value(),
            0x3000,
        )
        .unwrap();
        (owner, bases)
    }

    fn amd_pending_publish(
        unit_base: u64,
        domain_id: u16,
    ) -> (crate::dma_protection::DmaDomain<2>, crate::dma_protection::InvalidationRequest) {
        use crate::dma_protection::{DmaDomain, DmaPermissions, DomainIdLease};
        let lease = DomainIdLease::host_test_fixture(unit_base, domain_id);
        let endpoint =
            crate::acpi_tables::TranslatedEndpoint::host_test_fixture_amdvi(1, 0, 3, 0, unit_base);
        let mut domain = DmaDomain::<2>::new(&endpoint, lease, 48).unwrap();
        let (_, request) = domain
            .map(0x1000, 0x40_000, 0x1000, DmaPermissions { device_read: true, device_write: true })
            .unwrap();
        (domain, request)
    }

    #[test]
    fn amdvi_domain_invalidation_mints_evidence_that_completes_exactly_its_request() {
        use crate::dma_protection::{DmaAccess, DmaError, InvalidationCompletion};
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let (mut domain, request) = amd_pending_publish(AMD_BASE, 5);
        let device = request.device();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);

        let evidence = invalidate_with_path(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 8,
        )
        .unwrap();
        // Exactly the two commands, in order: all pages of domain 5
        // (S=1, PDE=1, all-ones address), then the completion wait.
        assert_eq!(
            fake.executed,
            std::vec![
                [AMDVI_COMMAND_INVALIDATE_IOMMU_PAGES | (5 << 32), 0x7fff_ffff_ffff_f003],
                [AMDVI_COMMAND_COMPLETION_WAIT | COMPLETION_PHYS | 1, AMDVI_DOMAIN_INVALIDATION_MARKER],
            ]
        );
        assert_eq!(fake.writes, 1);
        assert_eq!((evidence.request(), evidence.register_base()), (request, AMD_BASE));
        assert!(!domain.permits_access(device, 0x1000, 0x1000, DmaAccess::DeviceRead));
        assert_eq!(domain.record_invalidation_complete(evidence), Ok(InvalidationCompletion::Published));
        assert!(domain.permits_access(device, 0x1000, 0x1000, DmaAccess::DeviceRead));

        // A second invalidation on the now-idle ring works and its
        // evidence cannot complete a request that is no longer pending.
        let again = invalidate_with_path(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 8,
        )
        .unwrap();
        assert_eq!(fake.executed.len(), 4);
        assert_eq!(domain.record_invalidation_complete(again), Err(DmaError::InvalidationOutOfOrder));
    }

    #[test]
    fn invalidation_evidence_never_crosses_iommu_families() {
        use crate::dma_protection::DmaError;
        let (mut amd_domain, amd_request) = amd_pending_publish(AMD_BASE, 5);
        assert_eq!(
            amd_domain.record_invalidation_complete(VtdDomainIotlbFlushed::host_test_fixture(
                amd_request,
                AMD_BASE
            )),
            Err(DmaError::InvalidationOutOfOrder)
        );
        let (mut vtd_domain, vtd_request) = pending_publish_on(0xfeda_0000, 5);
        assert_eq!(
            vtd_domain.record_invalidation_complete(AmdViDomainInvalidated::host_test_fixture(
                vtd_request,
                0xfeda_0000
            )),
            Err(DmaError::InvalidationOutOfOrder)
        );
        // The matching family still completes each.
        assert!(amd_domain
            .record_invalidation_complete(AmdViDomainInvalidated::host_test_fixture(amd_request, AMD_BASE))
            .is_ok());
        assert!(vtd_domain
            .record_invalidation_complete(VtdDomainIotlbFlushed::host_test_fixture(vtd_request, 0xfeda_0000))
            .is_ok());
    }

    #[test]
    fn amdvi_domain_invalidation_refuses_before_any_write() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (mut owner, bases) = amd_owned_with_ring(&ring);
        let (_domain, request) = amd_pending_publish(AMD_BASE, 5);
        let (_other_domain, foreign_request) = amd_pending_publish(0xfed8_1000, 5);
        let fresh = |ring: &AmdViCommandBuffer<'_>| {
            AmdRingFake::translating(AMD_BASE, bases, ring, &completion, COMPLETION_PHYS)
        };
        type Knob = fn(&mut AmdRingFake);
        let cases: [(&str, Knob, IommuError); 9] = [
            ("base readback", |f| f.bases[0] ^= 0x1000, IommuError::BasesVerificationFailed),
            ("command buffer disabled", |f| f.control &= !AMDVI_CONTROL_COMMAND_BUFFER_ENABLE, IommuError::DeviceMismatch),
            ("unit not translating", |f| f.control &= !AMDVI_CONTROL_IOMMU_ENABLE, IommuError::DeviceMismatch),
            ("command buffer stopped", |f| f.status &= !AMDVI_STATUS_COMMAND_BUFFER_RUNNING, IommuError::DeviceMismatch),
            ("ring busy", |f| f.tail += AMDVI_COMMAND_BYTES as u64, IommuError::DeviceMismatch),
            ("ring not drained", |f| f.head = 0xff0, IommuError::DeviceMismatch),
            ("ring tail moved", |f| { f.head += 16; f.tail += 16; }, IommuError::DeviceMismatch),
            ("control all ones", |f| f.control = u64::MAX, IommuError::UnresponsiveRegisters),
            ("status all ones", |f| f.status = u64::MAX, IommuError::UnresponsiveRegisters),
        ];
        for (name, knob, expected) in cases {
            let mut fake = fresh(&ring);
            knob(&mut fake);
            let result = invalidate_with_path(
                &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 8,
            );
            assert_eq!(result.map(|_| ()), Err(expected), "{name}");
            assert_eq!((fake.writes, fake.executed.len(), ring.tail()), (0, 0, 0), "{name}");
        }

        let mut fake = fresh(&ring);
        let call = |owner: &AmdViUnitOwner,
                        fake: &mut AmdRingFake,
                        ring: &mut AmdViCommandBuffer<'_>,
                        phys: u64,
                        request,
                        polls| {
            invalidate_with_path(owner, &bases, fake, ring, &completion, phys, request, polls)
                .map(|_| ())
        };
        assert_eq!(call(&owner, &mut fake, &mut ring, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 0), Err(IommuError::InvalidPollBudget));
        assert_eq!(call(&owner, &mut fake, &mut ring, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(foreign_request), 8), Err(IommuError::DeviceMismatch));
        for phys in [0, COMPLETION_PHYS + 4, 1 << 48] {
            assert_eq!(call(&owner, &mut fake, &mut ring, phys, DmaTablesApplied::host_test_fixture(request), 8), Err(IommuError::InvalidPage));
        }
        let mut other_unit = fresh(&ring);
        other_unit.base = 0xfed8_1000;
        assert_eq!(call(&owner, &mut other_unit, &mut ring, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 8), Err(IommuError::DeviceMismatch));
        assert_eq!((fake.writes, other_unit.writes, ring.tail()), (0, 0, 0));

        // A ring other than the published one.
        let mut other_page = AmdViCommandPage::zeroed();
        let mut other_ring = AmdViCommandBuffer::new(&mut other_page, RING_PHYS + 0x1000, 1, 48, 0).unwrap();
        let mut fake = fresh(&other_ring);
        assert_eq!(
            call(&owner, &mut fake, &mut other_ring, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 8),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!((fake.writes, other_ring.tail()), (0, 0));

        // A revoked token.
        revoke_amdvi_bases_verified(&mut owner);
        let mut fake = fresh(&ring);
        assert_eq!(
            call(&owner, &mut fake, &mut ring, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 8),
            Err(IommuError::BasesVerificationFailed)
        );
        assert_eq!((fake.writes, ring.tail()), (0, 0));
    }

    #[test]
    fn amdvi_domain_invalidation_times_out_without_head_progress_or_completion_store() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let (_domain, request) = amd_pending_publish(AMD_BASE, 5);

        // The command processor never runs: the head stays put.
        let mut stalled = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        stalled.executes = false;
        // A stale marker left in the word must not count: it is cleared first.
        unsafe { completion.as_ptr().write_volatile(AMDVI_DOMAIN_INVALIDATION_MARKER) };
        assert_eq!(
            invalidate_with_path(&owner, &bases, &mut stalled, &mut ring, &completion, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 16)
                .map(|_| ()),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(completion.load(), 0);

        // The head advances but the completion store lands elsewhere.
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let mut lost = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        lost.stores_completion = false;
        assert_eq!(
            invalidate_with_path(&owner, &bases, &mut lost, &mut ring, &completion, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 16)
                .map(|_| ()),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(lost.executed.len(), 2);

        // The completion store lands but the head is not seen to pass it.
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let mut stuck_head = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        stuck_head.head_advances = false;
        assert_eq!(
            invalidate_with_path(&owner, &bases, &mut stuck_head, &mut ring, &completion, COMPLETION_PHYS, DmaTablesApplied::host_test_fixture(request), 16)
                .map(|_| ()),
            Err(IommuError::EnableTimeout)
        );
        assert_eq!(completion.load(), AMDVI_DOMAIN_INVALIDATION_MARKER);
    }

    fn ledger_request(
        vtd: bool,
        iova: u64,
        length: u64,
    ) -> (crate::dma_protection::DmaDomain<2>, crate::dma_protection::DmaMappingLease, crate::dma_protection::InvalidationRequest) {
        use crate::dma_protection::{DmaDomain, DmaPermissions, DomainIdLease};
        let lease = DomainIdLease::host_test_fixture(AMD_BASE, 7);
        let endpoint = if vtd {
            crate::acpi_tables::TranslatedEndpoint::host_test_fixture(1, 0, 3, 0, AMD_BASE)
        } else {
            crate::acpi_tables::TranslatedEndpoint::host_test_fixture_amdvi(1, 0, 3, 0, AMD_BASE)
        };
        let mut domain = DmaDomain::<2>::new(&endpoint, lease, 48).unwrap();
        let (lease, request) = domain
            .map(iova, 0x40_000, length, DmaPermissions { device_read: true, device_write: true })
            .unwrap();
        (domain, lease, request)
    }

    const LEDGER_DEVICE: PciFunction = PciFunction { segment: 1, bus: 0, device: 3, function: 0 };
    const LEDGER_RW: DmaPermissions = DmaPermissions { device_read: true, device_write: true };

    #[test]
    fn applied_tables_publish_then_revoke_exactly_the_ledger_range() {
        use crate::dma_protection::InvalidationCompletion;
        let mut pages = [const { IommuTablePage::zeroed() }; 6];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000, 0x14_000, 0x15_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::with_format(
            DmaTableFormat::AmdViMode4, LEDGER_DEVICE, &mut frames, &physical, 48,
        )
        .unwrap();
        // An unrelated mapping that the ledger request must not touch.
        tables.map_page(LEDGER_DEVICE, 0x9000, 0x90_000, LEDGER_RW).unwrap();

        let (mut domain, lease, publish) = ledger_request(false, 0x1000, 0x2000);
        let applied = tables.apply(publish).unwrap();
        assert_eq!(applied.request(), publish);
        assert_eq!(applied.root_address(), 0x10_000);
        assert_eq!(applied.format(), DmaTableFormat::AmdViMode4);
        assert!(tables.contains_mapping(LEDGER_DEVICE, 0x1000, 0x40_000, LEDGER_RW));
        assert!(tables.contains_mapping(LEDGER_DEVICE, 0x2000, 0x41_000, LEDGER_RW));
        assert!(!tables.contains_mapping(LEDGER_DEVICE, 0x3000, 0x42_000, LEDGER_RW));
        // Applying the same publish again finds the leaves present.
        assert_eq!(tables.apply(publish).err(), Some(IommuError::EntryAlreadyPresent));
        assert!(tables.contains_mapping(LEDGER_DEVICE, 0x2000, 0x41_000, LEDGER_RW));
        domain
            .record_invalidation_complete(AmdViDomainInvalidated::host_test_fixture(publish, AMD_BASE))
            .unwrap();

        let revoke = domain.unmap(lease).unwrap();
        let applied = tables.apply(revoke).unwrap();
        assert_eq!(applied.request(), revoke);
        assert!(!tables.contains_mapping(LEDGER_DEVICE, 0x1000, 0x40_000, LEDGER_RW));
        assert!(!tables.contains_mapping(LEDGER_DEVICE, 0x2000, 0x41_000, LEDGER_RW));
        assert!(tables.contains_mapping(LEDGER_DEVICE, 0x9000, 0x90_000, LEDGER_RW));
        // A second revoke finds no published leaves and changes nothing.
        assert_eq!(tables.apply(revoke).err(), Some(IommuError::MappingMismatch));
        assert!(matches!(
            domain.record_invalidation_complete(AmdViDomainInvalidated::host_test_fixture(revoke, AMD_BASE)),
            Ok(InvalidationCompletion::Revoked(_))
        ));
    }

    #[test]
    fn applied_tables_refuse_before_any_entry_changes() {
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];

        // Another device's tables.
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let mut frames = pages.each_mut();
        let other = PciFunction { function: 1, ..LEDGER_DEVICE };
        let mut tables =
            DmaPageTables::with_format(DmaTableFormat::AmdViMode4, other, &mut frames, &physical, 48)
                .unwrap();
        let (_, _, publish) = ledger_request(false, 0x1000, 0x1000);
        assert_eq!(tables.apply(publish).err(), Some(IommuError::DeviceMismatch));
        assert!(!tables.contains_mapping(other, 0x1000, 0x40_000, LEDGER_RW));

        // The other family's table encoding, both ways round.
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let mut frames = pages.each_mut();
        let mut vtd_tables = DmaPageTables::new(LEDGER_DEVICE, &mut frames, &physical, 48).unwrap();
        assert_eq!(vtd_tables.apply(publish).err(), Some(IommuError::ForeignTable));
        assert!(!vtd_tables.contains_mapping(LEDGER_DEVICE, 0x1000, 0x40_000, LEDGER_RW));
        let (_, _, vtd_publish) = ledger_request(true, 0x1000, 0x1000);
        assert!(vtd_tables.apply(vtd_publish).is_ok());
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let mut frames = pages.each_mut();
        let mut amd_tables = DmaPageTables::with_format(
            DmaTableFormat::AmdViMode4, LEDGER_DEVICE, &mut frames, &physical, 48,
        )
        .unwrap();
        assert_eq!(amd_tables.apply(vtd_publish).err(), Some(IommuError::ForeignTable));

        // A revoke whose second leaf is not the published one clears
        // neither leaf.
        let (mut domain, lease, publish) = ledger_request(false, 0x1000, 0x2000);
        amd_tables.map_page(LEDGER_DEVICE, 0x1000, 0x40_000, LEDGER_RW).unwrap();
        amd_tables
            .map_page(LEDGER_DEVICE, 0x2000, 0x41_000, DmaPermissions { device_read: true, device_write: false })
            .unwrap();
        domain
            .record_invalidation_complete(AmdViDomainInvalidated::host_test_fixture(publish, AMD_BASE))
            .unwrap();
        let revoke = domain.unmap(lease).unwrap();
        assert_eq!(amd_tables.apply(revoke).err(), Some(IommuError::MappingMismatch));
        assert!(amd_tables.contains_mapping(LEDGER_DEVICE, 0x1000, 0x40_000, LEDGER_RW));
    }

    #[test]
    fn applied_publish_that_runs_out_of_tables_removes_its_own_leaves() {
        // Four table pages hold one complete walk; the second page of a
        // range across a 2-MiB boundary needs a fifth.
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut frames = pages.each_mut();
        let mut tables = DmaPageTables::with_format(
            DmaTableFormat::AmdViMode4, LEDGER_DEVICE, &mut frames, &physical, 48,
        )
        .unwrap();
        let (_, _, publish) = ledger_request(false, 0x1f_f000, 0x2000);
        assert_eq!(tables.apply(publish).err(), Some(IommuError::TableFull));
        assert!(!tables.contains_mapping(LEDGER_DEVICE, 0x1f_f000, 0x40_000, LEDGER_RW));
        assert!(!tables.contains_mapping(LEDGER_DEVICE, 0x20_0000, 0x41_000, LEDGER_RW));
    }

    #[test]
    fn invalidation_producers_refuse_tables_of_the_other_family() {
        let _state = amdvi_state_guard();
        // AMD-Vi producer handed a request applied to VT-d tables.
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let (_, request) = amd_pending_publish(AMD_BASE, 5);
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        let foreign = DmaTablesApplied { request, root: 0x1000, format: DmaTableFormat::VtdSecondLevel };
        assert_eq!(
            invalidate_with_path(&owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, foreign, 8)
                .err(),
            Some(IommuError::ForeignTable)
        );
        assert!(fake.executed.is_empty());
        assert_eq!(ring.tail(), 0);
        drop(owner);

        // VT-d producer handed a request applied to AMD-Vi tables.
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (vtd_owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let (_, request) = pending_publish_on(0xfeda_0000, 5);
        let mut iotlb = IotlbFake::translating(0xfeda_0000, 0x30_000);
        let foreign = DmaTablesApplied { request, root: 0x1000, format: DmaTableFormat::AmdViMode4 };
        assert_eq!(
            flush_with_path(&vtd_owner, &root, &mut iotlb, foreign, 4).err(),
            Some(IommuError::ForeignTable)
        );
        assert!(iotlb.writes.is_empty());
    }

    /// Run the VT-d producer with a root and context table that route the
    /// request's device and domain to the applied tables (ADR-0154), so
    /// the other checks can be tested on their own.
    fn flush_with_path<R: IommuUnitRegisters>(
        owner: &VtdUnitOwner,
        root: &VtdRootTableVerified,
        regs: &mut R,
        applied: DmaTablesApplied,
        max_polls: usize,
    ) -> Result<VtdDomainIotlbFlushed, IommuError> {
        let request = applied.request();
        let device = request_function(request);
        let mut root_page = IommuTablePage::zeroed();
        let mut context_page = IommuTablePage::zeroed();
        let mut context = VtdContextTable::new(&mut context_page, 0x7f_000, owner.segment, 48).unwrap();
        let _ = context.install_second_level(device, request.domain_id(), applied.root_address());
        let mut root_table =
            VtdRootTable::new(&mut root_page, root.root_table_address, owner.segment, 48).unwrap();
        let _ = root_table.install_context_table(device.bus, &context);
        flush_vtd_domain_iotlb(owner, root, regs, &root_table, &context, applied, max_polls)
    }

    /// Run the AMD-Vi producer with a device table at the verified base
    /// whose entry routes the request's device and domain to the applied
    /// tables (ADR-0154).
    #[allow(clippy::too_many_arguments)]
    fn invalidate_with_path<R: IommuUnitRegisters>(
        owner: &AmdViUnitOwner,
        bases: &AmdViBasesVerified,
        regs: &mut R,
        ring: &mut AmdViCommandBuffer<'_>,
        completion: &AmdViCompletionWord,
        completion_phys: u64,
        applied: DmaTablesApplied,
        max_polls: usize,
    ) -> Result<AmdViDomainInvalidated, IommuError> {
        let request = applied.request();
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let mut device_table = AmdViDeviceTable::new(&mut pages, &physical, owner.segment, 48).unwrap();
        let _ = device_table.install_translation(
            request_function(request),
            request.domain_id(),
            applied.root_address(),
            DmaPermissions { device_read: true, device_write: true },
        );
        invalidate_amdvi_domain(
            owner, bases, regs, ring, completion, completion_phys, &device_table, applied, max_polls,
        )
    }

    #[test]
    fn vtd_flush_requires_the_live_context_path_to_the_applied_tables() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let (_, request) = pending_publish_on(0xfeda_0000, 5);
        let device = request_function(request);
        // (root table address, context entry domain, context entry root, bus routed)
        let cases = [
            (0x31_000, 5, 0x1000, true, Err(IommuError::BasesVerificationFailed)),
            (0x30_000, 6, 0x1000, true, Err(IommuError::MappingMismatch)),
            (0x30_000, 5, 0x2000, true, Err(IommuError::MappingMismatch)),
            (0x30_000, 5, 0x1000, false, Err(IommuError::MappingMismatch)),
            (0x30_000, 5, 0x1000, true, Ok(())),
        ];
        for (root_address, domain, table_root, routed, expected) in cases {
            let mut root_page = IommuTablePage::zeroed();
            let mut context_page = IommuTablePage::zeroed();
            let mut context = VtdContextTable::new(&mut context_page, 0x7f_000, 0, 48).unwrap();
            context.install_second_level(device, domain, table_root).unwrap();
            let mut root_table = VtdRootTable::new(&mut root_page, root_address, 0, 48).unwrap();
            if routed {
                root_table.install_context_table(device.bus, &context).unwrap();
            }
            let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
            let result = flush_vtd_domain_iotlb(
                &owner,
                &root,
                &mut fake,
                &root_table,
                &context,
                DmaTablesApplied::host_test_fixture(request),
                4,
            );
            assert_eq!(result.map(|_| ()), expected, "root={root_address:#x} domain={domain} table={table_root:#x} routed={routed}");
            if expected.is_err() {
                assert!(fake.writes.is_empty());
            }
        }
        // A context entry for another function on the bus does not route.
        let mut root_page = IommuTablePage::zeroed();
        let mut context_page = IommuTablePage::zeroed();
        let mut context = VtdContextTable::new(&mut context_page, 0x7f_000, 0, 48).unwrap();
        context
            .install_second_level(PciFunction { function: 1, ..device }, 5, 0x1000)
            .unwrap();
        let mut root_table = VtdRootTable::new(&mut root_page, 0x30_000, 0, 48).unwrap();
        root_table.install_context_table(device.bus, &context).unwrap();
        let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
        assert_eq!(
            flush_vtd_domain_iotlb(
                &owner,
                &root,
                &mut fake,
                &root_table,
                &context,
                DmaTablesApplied::host_test_fixture(request),
                4,
            )
            .err(),
            Some(IommuError::MappingMismatch)
        );
        assert!(fake.writes.is_empty());
    }

    #[test]
    fn amdvi_invalidation_requires_the_live_device_table_entry_for_the_applied_tables() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let (_, request) = amd_pending_publish(AMD_BASE, 5);
        let device = request_function(request);
        let read_only = DmaPermissions { device_read: true, device_write: false };
        // (device table address, entry device, entry domain, entry root)
        let cases = [
            (0x2000, device, 5, 0x1000, Err(IommuError::BasesVerificationFailed)),
            (0x1000, device, 6, 0x1000, Err(IommuError::MappingMismatch)),
            (0x1000, device, 5, 0x2000, Err(IommuError::MappingMismatch)),
            (0x1000, PciFunction { function: 1, ..device }, 5, 0x1000, Err(IommuError::MappingMismatch)),
            // A read-only DTE still routes the domain to these tables.
            (0x1000, device, 5, 0x1000, Ok(())),
        ];
        for (table_address, entry_device, domain, table_root, expected) in cases {
            let mut pages = [IommuTablePage::zeroed()];
            let physical = [table_address];
            let mut device_table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
            device_table.install_translation(entry_device, domain, table_root, read_only).unwrap();
            let mut fake =
                AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
            let tail_before = ring.tail();
            let result = invalidate_amdvi_domain(
                &owner,
                &bases,
                &mut fake,
                &mut ring,
                &completion,
                COMPLETION_PHYS,
                &device_table,
                DmaTablesApplied::host_test_fixture(request),
                8,
            );
            assert_eq!(result.map(|_| ()), expected, "table={table_address:#x} domain={domain} root={table_root:#x}");
            if expected.is_err() {
                assert!(fake.executed.is_empty());
                assert_eq!(ring.tail(), tail_before);
            }
        }
    }

    #[test]
    fn domain_iotlb_flush_drains_exactly_the_dma_the_unit_can_drain() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let base = VTD_IOTLB_INVALIDATE | VTD_IOTLB_DOMAIN_REQUEST | (5 << 32);
        for (cap_bits, command_bits, reads, writes) in [
            (0, 0, false, false),
            (VTD_CAP_DRAIN_WRITE, VTD_IOTLB_DRAIN_WRITE, false, true),
            (VTD_CAP_DRAIN_READ, VTD_IOTLB_DRAIN_READ, true, false),
            (
                VTD_CAP_DRAIN_READ | VTD_CAP_DRAIN_WRITE,
                VTD_IOTLB_DRAIN_READ | VTD_IOTLB_DRAIN_WRITE,
                true,
                true,
            ),
        ] {
            let (_, request) = pending_publish_on(0xfeda_0000, 5);
            let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
            fake.cap |= cap_bits;
            let evidence = flush_with_path(
                &owner,
                &root,
                &mut fake,
                DmaTablesApplied::host_test_fixture(request),
                4,
            )
            .unwrap();
            assert_eq!(fake.writes, [(IotlbFake::IOTLB, base | command_bits)]);
            assert_eq!(evidence.drain(), VtdDmaDrain { reads, writes });
        }
        // Encodings as published by Linux v6.12 and FreeBSD 14.1 (IOTLB
        // DR bit 49, DW bit 48) and QEMU 8.2.2 (CAP DRD bit 55, DWD 54).
        assert_eq!(VTD_IOTLB_DRAIN_READ, 0x0002_0000_0000_0000);
        assert_eq!(VTD_IOTLB_DRAIN_WRITE, 0x0001_0000_0000_0000);
        assert_eq!(VTD_CAP_DRAIN_READ, 0x0080_0000_0000_0000);
        assert_eq!(VTD_CAP_DRAIN_WRITE, 0x0040_0000_0000_0000);
        // The drain bits sit outside DID, IIRG and IVT, so they cannot
        // change which domain is invalidated.
        assert_eq!(
            (VTD_IOTLB_DRAIN_READ | VTD_IOTLB_DRAIN_WRITE)
                & (VTD_IOTLB_INVALIDATE | (3 << 60) | (0xffff << VTD_IOTLB_DID_SHIFT)),
            0
        );
    }

    pub(super) const DETACH_DEVICE: crate::dma_protection::PciDevice =
        crate::dma_protection::PciDevice { segment: 0, bus: 0, device: 4, function: 0 };

    /// Root -> context path for `DETACH_DEVICE` routing `domain` to
    /// `table_root`, built in the given pages (ADR-0156 tests).
    pub(super) fn detach_path<'a>(
        root_page: &'a mut IommuTablePage,
        context_page: &'a mut IommuTablePage,
        root_address: u64,
        domain: u16,
        table_root: u64,
        routed: bool,
    ) -> (VtdRootTable<'a>, VtdContextTable<'a>) {
        let device = function_of(DETACH_DEVICE);
        let mut context = VtdContextTable::new(context_page, 0x7f_000, 0, 48).unwrap();
        context.install_second_level(device, domain, table_root).unwrap();
        let mut root_table = VtdRootTable::new(root_page, root_address, 0, 48).unwrap();
        if routed {
            root_table.install_context_table(device.bus, &context).unwrap();
        }
        (root_table, context)
    }

    #[test]
    fn vtd_detach_clears_the_entry_then_flushes_context_cache_then_domain_iotlb() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let target = DetachTarget::host_test_fixture(0xfeda_0000, IommuFamily::IntelVtd, DETACH_DEVICE, 5);
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) =
            detach_path(&mut root_page, &mut context_page, 0x30_000, 5, 0x1000, true);
        let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
        fake.cap |= VTD_CAP_DRAIN_READ | VTD_CAP_DRAIN_WRITE;
        let detached =
            detach_vtd_domain(&owner, &root, &mut fake, &root_table, &mut context, target, 0x1000, 4)
                .unwrap();
        assert_eq!(detached.target(), target);
        assert_eq!(detached.register_base(), 0xfeda_0000);
        assert_eq!(detached.granularity(), VtdIotlbGranularity::Domain);
        assert_eq!(detached.drain(), VtdDmaDrain { reads: true, writes: true });
        assert!(context.is_absent(function_of(DETACH_DEVICE)));
        // Literal encodings (ADR-0173): CCMD ICC|CIRG=device|SID 00:04.0
        // (0x20) at 31:16|DID, then IOTLB IVT|IIRG=domain|DR|DW|DID.
        assert_eq!(
            fake.writes,
            vec![
                (0x28, (1 << 63) | (3 << 61) | (0x20 << 16) | 5),
                (IotlbFake::IOTLB, (1 << 63) | (2 << 60) | (1 << 49) | (1 << 48) | (5 << 32)),
            ]
        );
        // The fake widened the request to global, which still covers it.
        assert_eq!(detached.context_cache(), VtdContextCacheGranularity::Global);
        // Device and domain CAIG are reported as such.
        for (actual, granularity) in [
            (VTD_CCMD_ACTUAL_DEVICE, VtdContextCacheGranularity::Device),
            (VTD_CCMD_ACTUAL_DOMAIN, VtdContextCacheGranularity::Domain),
        ] {
            let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
            let (root_table, mut context) =
                detach_path(&mut root_page, &mut context_page, 0x30_000, 5, 0x1000, true);
            let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
            fake.ccmd_actual = actual;
            let detached =
                detach_vtd_domain(&owner, &root, &mut fake, &root_table, &mut context, target, 0x1000, 4)
                    .unwrap();
            assert_eq!(detached.context_cache(), granularity);
        }
    }

    #[test]
    fn vtd_device_context_command_matches_qemu_linux_and_freebsd() {
        let device = PciFunction { segment: 0, bus: 0x41, device: 0x1f, function: 7 };
        assert_eq!(vtd_source_id(device), 0x41ff);
        assert_eq!(vtd_source_id(PciFunction { segment: 0, bus: 0, device: 2, function: 0 }), 0x10);
        assert_eq!(vtd_source_id(PciFunction { segment: 0, bus: 3, device: 0, function: 1 }), 0x301);
        let value = vtd_ccmd_device(device, 0x1234);
        assert_eq!(value, 0xe000_0000_41ff_1234);
        // QEMU: CIRG, VTD_CCMD_SID, VTD_CCMD_FM, VTD_CCMD_DID.
        assert_eq!(value & (3 << 61), 3 << 61);
        assert_eq!((value >> 16) & 0xffff, 0x41ff);
        assert_eq!((value >> 32) & 3, 0);
        assert_eq!(value & 0xffff, 0x1234);
        // Linux DMA_CCMD_ICC | DMA_CCMD_DEVICE_INVL | DMA_CCMD_SID(sid)
        // | DMA_CCMD_FM(0) | DMA_CCMD_DID(did).
        assert_eq!(value, (1 << 63) | (3 << 61) | (0x41ff << 16) | 0x1234);
        // CAIG decoding: QEMU *_INVL_A and FreeBSD DMAR_CCMD_CAIG_*.
        assert_eq!(vtd_ccmd_actual(1 << 59), Some(VtdContextCacheGranularity::Global));
        assert_eq!(vtd_ccmd_actual(2 << 59), Some(VtdContextCacheGranularity::Domain));
        assert_eq!(vtd_ccmd_actual(3 << 59), Some(VtdContextCacheGranularity::Device));
        assert_eq!(vtd_ccmd_actual(0), None);
        assert_eq!(vtd_ccmd_actual(!(3 << 59)), None);
    }

    #[test]
    fn vtd_detach_refuses_before_any_write_unless_it_detaches_exactly_the_target() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let target = DetachTarget::host_test_fixture(0xfeda_0000, IommuFamily::IntelVtd, DETACH_DEVICE, 5);
        let amd = DetachTarget::host_test_fixture(0xfeda_0000, IommuFamily::AmdVi, DETACH_DEVICE, 5);
        let other_unit = DetachTarget::host_test_fixture(0xfedb_0000, IommuFamily::IntelVtd, DETACH_DEVICE, 5);
        // (target, root address, entry domain, entry table root, routed,
        //  table root asked, polls, ccmd busy, queued invalidation, expected)
        let cases = [
            (amd, 0x30_000, 5, 0x1000, true, 0x1000, 4, false, false, IommuError::ForeignTable),
            (other_unit, 0x30_000, 5, 0x1000, true, 0x1000, 4, false, false, IommuError::DeviceMismatch),
            (target, 0x31_000, 5, 0x1000, true, 0x1000, 4, false, false, IommuError::BasesVerificationFailed),
            (target, 0x30_000, 6, 0x1000, true, 0x1000, 4, false, false, IommuError::MappingMismatch),
            (target, 0x30_000, 5, 0x2000, true, 0x1000, 4, false, false, IommuError::MappingMismatch),
            (target, 0x30_000, 5, 0x1000, false, 0x1000, 4, false, false, IommuError::MappingMismatch),
            (target, 0x30_000, 5, 0x1000, true, 0x1000, 0, false, false, IommuError::InvalidPollBudget),
            (target, 0x30_000, 5, 0x1000, true, 0x1000, 4, true, false, IommuError::DeviceMismatch),
            (target, 0x30_000, 5, 0x1000, true, 0x1000, 4, false, true, IommuError::DeviceMismatch),
        ];
        for (target, root_address, domain, table_root, routed, asked, polls, busy, queued, expected) in cases {
            let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
            let (root_table, mut context) =
                detach_path(&mut root_page, &mut context_page, root_address, domain, table_root, routed);
            let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
            if busy {
                fake.ccmd = VTD_CCMD_INVALIDATE;
            }
            if queued {
                fake.gsts |= VTD_GSTS_QUEUED_INVALIDATION;
            }
            let result =
                detach_vtd_domain(&owner, &root, &mut fake, &root_table, &mut context, target, asked, polls);
            assert_eq!(result.err(), Some(expected));
            assert!(fake.writes.is_empty());
            assert!(context.contains_second_level(function_of(DETACH_DEVICE), domain, table_root));
        }
        // An accessor for another unit, with a target and path for the
        // owned one: refused before any write, entry kept.
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) = detach_path(&mut root_page, &mut context_page, 0x30_000, 5, 0x1000, true);
        let mut fake = IotlbFake::translating(0xfedb_0000, 0x30_000);
        assert_eq!(
            detach_vtd_domain(&owner, &root, &mut fake, &root_table, &mut context, target, 0x1000, 4).err(),
            Some(IommuError::DeviceMismatch)
        );
        assert!(fake.writes.is_empty());
        assert!(context.contains_second_level(function_of(DETACH_DEVICE), 5, 0x1000));
    }

    #[test]
    fn vtd_detach_that_fails_after_clearing_the_entry_leaves_the_device_blocked_without_evidence() {
        let _state = amdvi_state_guard();
        let unit = declared_vtd(0xfeda_0000);
        let mut publisher = FakeUnitRegisters::vtd(0xfeda_0000, 0, None);
        let (owner, root) = vtd_owned_published(&mut publisher, unit, 0x30_000);
        let target = DetachTarget::host_test_fixture(0xfeda_0000, IommuFamily::IntelVtd, DETACH_DEVICE, 5);
        // (context cache completes, its actual granularity, IOTLB completes, expected, IOTLB written)
        let cases = [
            (false, VTD_CCMD_ACTUAL_GLOBAL, true, IommuError::EnableTimeout, false),
            (true, 0, true, IommuError::DeviceMismatch, false),
            (true, VTD_CCMD_ACTUAL_GLOBAL, false, IommuError::EnableTimeout, true),
        ];
        for (cc_completes, cc_actual, iotlb_completes, expected, iotlb_written) in cases {
            let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
            let (root_table, mut context) =
                detach_path(&mut root_page, &mut context_page, 0x30_000, 5, 0x1000, true);
            let mut fake = IotlbFake::translating(0xfeda_0000, 0x30_000);
            fake.ccmd_completes = cc_completes;
            fake.ccmd_actual = cc_actual;
            if !iotlb_completes {
                fake.clear_after = None;
            }
            let result =
                detach_vtd_domain(&owner, &root, &mut fake, &root_table, &mut context, target, 0x1000, 4);
            assert_eq!(result.err(), Some(expected));
            assert!(context.is_absent(function_of(DETACH_DEVICE)));
            assert_eq!(fake.writes.iter().any(|(offset, _)| *offset == IotlbFake::IOTLB), iotlb_written);
        }
    }

    #[test]
    fn amdvi_detach_blocks_the_entry_then_invalidates_it_and_the_domain_before_its_completion_wait() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let device = PciDevice { segment: 1, bus: 0, device: 3, function: 0 };
        let target = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::AmdVi, device, 5);
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
        table
            .install_translation(function_of(device), 5, 0x1000, DmaPermissions { device_read: true, device_write: false })
            .unwrap();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        let detached = detach_amdvi_domain(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, target, 0x1000, 8,
        )
        .unwrap();
        assert_eq!((detached.target(), detached.register_base()), (target, AMD_BASE));
        assert!(table.is_blocked(function_of(device)));
        // Literal encodings: DTE word 0 V|TV, nothing else; then
        // INVALIDATE_DEVTAB_ENTRY(devid 0x18), INVALIDATE_IOMMU_PAGES S=1
        // PDE=1 all pages of domain 5, COMPLETION_WAIT S=1 with the marker.
        assert_eq!(pages[0].entries[0x18 * 4..0x18 * 4 + 4], [0b11, 0, 0, 0]);
        assert_eq!(
            fake.executed,
            vec![
                [(0x2 << 60) | 0x18, 0],
                [(0x3 << 60) | (5 << 32), 0x7fff_ffff_ffff_f000 | 0b11],
                [(0x1 << 60) | COMPLETION_PHYS | 1, AMDVI_DOMAIN_DETACH_MARKER],
            ]
        );
    }

    #[test]
    fn amdvi_detach_refuses_before_any_write_unless_it_detaches_exactly_the_target() {
        let _state = amdvi_state_guard();
        let device = PciDevice { segment: 1, bus: 0, device: 3, function: 0 };
        let target = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::AmdVi, device, 5);
        let vtd = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::IntelVtd, device, 5);
        let other_unit = DetachTarget::host_test_fixture(AMD_BASE + 0x1000, IommuFamily::AmdVi, device, 5);
        // (target, entry domain, entry root, root asked, ring busy, polls, expected)
        let cases = [
            (vtd, 5, 0x1000, 0x1000, false, 8, IommuError::ForeignTable),
            (other_unit, 5, 0x1000, 0x1000, false, 8, IommuError::DeviceMismatch),
            (target, 6, 0x1000, 0x1000, false, 8, IommuError::MappingMismatch),
            (target, 5, 0x2000, 0x1000, false, 8, IommuError::MappingMismatch),
            (target, 5, 0x1000, 0x1000, true, 8, IommuError::DeviceMismatch),
            (target, 5, 0x1000, 0x1000, false, 0, IommuError::InvalidPollBudget),
        ];
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        for (target, domain, entry_root, asked, busy, polls, expected) in cases {
            let mut pages = [IommuTablePage::zeroed()];
            let physical = [bases.device_table_base & !0xfff];
            let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
            table.install_translation(function_of(device), domain, entry_root, LEDGER_RW).unwrap();
            let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
            if busy {
                fake.head = 0x10;
            }
            let result = detach_amdvi_domain(
                &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, target, asked,
                polls,
            );
            assert_eq!(result.err(), Some(expected));
            assert_eq!((fake.writes, ring.tail()), (0, 0));
            assert!(table.routes(function_of(device), domain, entry_root));
        }
    }

    #[test]
    fn amdvi_detach_without_its_completion_marker_leaves_the_device_blocked_without_evidence() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let device = PciDevice { segment: 1, bus: 0, device: 3, function: 0 };
        let target = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::AmdVi, device, 5);
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
        table.install_translation(function_of(device), 5, 0x1000, LEDGER_RW).unwrap();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        fake.stores_completion = false;
        let result = detach_amdvi_domain(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, target, 0x1000, 8,
        );
        assert_eq!(result.err(), Some(IommuError::EnableTimeout));
        assert!(table.is_blocked(function_of(device)));
    }

    #[test]
    fn amdvi_attach_routes_a_blocked_device_and_flushes_before_it_returns() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let device = PciDevice { segment: 1, bus: 0, device: 3, function: 0 };
        let target = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::AmdVi, device, 5);
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
        table.block_interrupts(0x7000, &[]).unwrap();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        attach_amdvi_domain(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, target, 0x9000, 8,
        )
        .unwrap();
        assert!(table.contains_translation(function_of(device), 5, 0x9000, LEDGER_RW));
        // Its interrupts stay blocked, and it is the only one let through.
        assert_eq!(table.interrupt_table(function_of(device)), Some((0x7000, 9)));
        assert_eq!(table.default_deny_audit(), Some(1));
        assert_eq!(
            fake.executed,
            vec![
                [(0x2 << 60) | 0x18, 0],
                [(0x3 << 60) | (5 << 32), 0x7fff_ffff_ffff_f000 | 0b11],
                [(0x1 << 60) | COMPLETION_PHYS | 1, AMDVI_DOMAIN_ATTACH_MARKER],
            ]
        );
    }

    #[test]
    fn amdvi_attach_refuses_before_any_write_and_blocks_again_without_its_marker() {
        let _state = amdvi_state_guard();
        let device = PciDevice { segment: 1, bus: 0, device: 3, function: 0 };
        let target = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::AmdVi, device, 5);
        let vtd = DetachTarget::host_test_fixture(AMD_BASE, IommuFamily::IntelVtd, device, 5);
        let other_unit = DetachTarget::host_test_fixture(AMD_BASE + 0x1000, IommuFamily::AmdVi, device, 5);
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        // (target, root, already routed, interrupts blocked, ring busy, polls, expected)
        let cases = [
            (vtd, 0x9000, false, true, false, 8, IommuError::ForeignTable),
            (other_unit, 0x9000, false, true, false, 8, IommuError::DeviceMismatch),
            (target, 0x9000, true, true, false, 8, IommuError::EntryAlreadyPresent),
            (target, 0x9000, false, false, false, 8, IommuError::MappingMismatch),
            (target, 0x9000, false, true, true, 8, IommuError::DeviceMismatch),
            (target, 0x9000, false, true, false, 0, IommuError::InvalidPollBudget),
            (target, 0x9001, false, true, false, 8, IommuError::InvalidPage),
        ];
        for (target, root, routed, interrupts, busy, polls, expected) in cases {
            let mut pages = [IommuTablePage::zeroed()];
            let physical = [bases.device_table_base & !0xfff];
            let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
            if interrupts {
                table.block_interrupts(0x7000, &[]).unwrap();
            }
            if routed {
                table.install_translation(function_of(device), 6, 0x1000, LEDGER_RW).unwrap();
            }
            let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
            if busy {
                fake.head = 0x10;
            }
            let result = attach_amdvi_domain(
                &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, target, root, polls,
            );
            assert_eq!(result, Err(expected));
            assert_eq!((fake.writes, ring.tail()), (0, 0));
            assert_eq!(table.default_deny_audit(), Some(usize::from(routed)));
        }
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
        table.block_interrupts(0x7000, &[]).unwrap();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        fake.stores_completion = false;
        let result = attach_amdvi_domain(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, target, 0x9000, 8,
        );
        assert_eq!(result, Err(IommuError::EnableTimeout));
        assert!(table.is_blocked(function_of(device)));
        assert_eq!(table.interrupt_table(function_of(device)), Some((0x7000, 9)));
    }

    #[test]
    fn amdvi_interrupts_move_between_tables_and_stay_where_they_were_without_an_answer() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let device = PciFunction { segment: 1, bus: 0, device: 3, function: 0 };
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let mut table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
        table.block_interrupts(0x7000, &[]).unwrap();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        // (from, to, polls, expected)
        for (old, new, polls, expected) in [
            (0x8000, 0x9000, 8, IommuError::MappingMismatch),
            (0x7000, 0x7000, 8, IommuError::MappingMismatch),
            (0x7000, 0x9001, 8, IommuError::InvalidPage),
            (0x7000, 0x9000, 0, IommuError::InvalidPollBudget),
        ] {
            let refused = route_amdvi_interrupts(
                &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, device, (old, new),
                polls,
            );
            assert_eq!(refused, Err(expected));
            assert_eq!((fake.writes, table.interrupt_table(device)), (0, Some((0x7000, 9))));
        }
        route_amdvi_interrupts(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, device, (0x7000, 0x9000),
            8,
        )
        .unwrap();
        assert_eq!(table.interrupt_table(device), Some((0x9000, 9)));
        assert_eq!(table.interrupt_audit(0x7000).unwrap().own, 1);
        assert_eq!(
            fake.executed,
            vec![
                [(0x2 << 60) | 0x18, 0],
                [(0x5 << 60) | 0x18, 0],
                [(0x1 << 60) | COMPLETION_PHYS | 1, AMDVI_INTERRUPT_ROUTE_MARKER],
            ]
        );
        fake.stores_completion = false;
        let silent = route_amdvi_interrupts(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &mut table, device, (0x9000, 0x7000),
            8,
        );
        assert_eq!((silent, table.interrupt_table(device)), (Err(IommuError::EnableTimeout), Some((0x9000, 9))));
    }

    #[test]
    fn amdvi_completion_wait_never_ends_on_the_rings_last_command() {
        let last = (MMIO_PAGE_SIZE - AMDVI_COMMAND_BYTES) as u16;
        for (tail, head, expected) in [(last, last, 0x10), (last - 0x10, last - 0x10, last), (0, 0, 0x10)] {
            let mut page = AmdViCommandPage::zeroed();
            let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, tail).unwrap();
            assert_eq!(ring.completion_wait(COMPLETION_PHYS, 7, head), Ok(expected));
            let at = |offset: u16| page.entries[usize::from(offset) / AMDVI_COMMAND_BYTES].words;
            if tail == last {
                assert_eq!(at(last), [0x1 << 60, 0]);
            }
            assert_eq!(at(expected - 0x10), [(0x1 << 60) | COMPLETION_PHYS | 1, 7]);
        }
        // Full but for the last slot: refused, as any other command is.
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, last).unwrap();
        assert_eq!(ring.completion_wait(COMPLETION_PHYS, 7, 0x10), Err(IommuError::TableFull));
    }

    #[test]
    fn amdvi_forgets_every_covered_device_in_batches_each_waited_for() {
        let _state = amdvi_state_guard();
        let mut page = AmdViCommandPage::zeroed();
        let mut ring = AmdViCommandBuffer::new(&mut page, RING_PHYS, 1, 48, 0).unwrap();
        let completion = AmdViCompletionWord::new();
        let (owner, bases) = amd_owned_with_ring(&ring);
        let mut pages = [IommuTablePage::zeroed()];
        let physical = [bases.device_table_base & !0xfff];
        let table = AmdViDeviceTable::new(&mut pages, &physical, 1, 48).unwrap();
        let mut fake = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        let forgotten = forget_amdvi_devices(
            &owner, &bases, &mut fake, &mut ring, &completion, COMPLETION_PHYS, &table, 80,
        );
        assert_eq!(forgotten, Ok(128));
        let mut expected = vec![];
        for id in 0..128u64 {
            expected.push([(0x2 << 60) | id, 0]);
            if id % 64 == 63 {
                expected.push([(0x1 << 60) | COMPLETION_PHYS | 1, id - 62]);
            }
        }
        assert_eq!(fake.executed, expected);
        // A unit that never answers is an error, not a success.
        let mut silent = AmdRingFake::translating(AMD_BASE, bases, &ring, &completion, COMPLETION_PHYS);
        silent.head = u64::from(ring.tail());
        silent.tail = silent.head;
        silent.stores_completion = false;
        let refused = forget_amdvi_devices(
            &owner, &bases, &mut silent, &mut ring, &completion, COMPLETION_PHYS, &table, 80,
        );
        assert_eq!(refused, Err(IommuError::EnableTimeout));
    }

    /// Event-log register model for the ADR-0181 drain.
    struct EventFake {
        base: u64,
        event_log_base: u64,
        status: u64,
        tail: u64,
        writes: std::vec::Vec<(u64, u64)>,
    }

    impl IommuUnitRegisters for EventFake {
        fn register_base(&self) -> u64 {
            self.base
        }

        fn read32(&mut self, _offset: u64) -> Result<u32, IommuError> {
            Err(IommuError::RegisterOutOfRange)
        }

        fn write32(&mut self, _offset: u64, _value: u32) -> Result<(), IommuError> {
            Err(IommuError::RegisterOutOfRange)
        }

        fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
            match offset {
                AMDVI_REG_EVENT_LOG_BASE => Ok(self.event_log_base),
                AMDVI_REG_STATUS => Ok(self.status),
                AMDVI_REG_EVENT_LOG_TAIL => Ok(self.tail),
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
            self.writes.push((offset, value));
            match offset {
                AMDVI_REG_EVENT_LOG_HEAD => Ok(()),
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }
    }

    const EVENT_PHYS: u64 = 0x9_0000;

    /// Claim and publish an AMD-Vi unit whose event-log base is the log's
    /// own register value.
    fn amd_owned_with_log(log: &AmdViEventLog<'_>) -> (AmdViUnitOwner, AmdViBasesVerified) {
        let unit = declared_amdvi(AMD_BASE);
        let mut owner = claim_amdvi_unit(unit).unwrap();
        let mut publisher = FakeUnitRegisters::amdvi(AMD_BASE, 0, Some(0));
        let bases =
            publish_and_verify_amdvi_bases(&mut owner, &mut publisher, unit, 0x1000, 0x2000, log.register_value())
                .unwrap();
        (owner, bases)
    }

    fn event_fake(bases: &AmdViBasesVerified, tail: u64) -> EventFake {
        EventFake { base: AMD_BASE, event_log_base: bases.event_log_base, status: 0, tail, writes: vec![] }
    }

    #[test]
    fn drain_hands_each_logged_fault_to_the_sink_counts_the_rest_and_writes_the_head() {
        let _state = amdvi_state_guard();
        let mut page = AmdViEventPage::zeroed();
        let mut log = AmdViEventLog::new(&mut page, EVENT_PHYS, 1, 48).unwrap();
        log.write_record_for_test(0, io_page_fault_record(0x1000, 0x2060_0005));
        log.write_record_for_test(16, io_page_fault_record(0x2000, 0x5000_0000));
        log.write_record_for_test(32, io_page_fault_record(0x3000, 0x2010_0005));
        let (owner, bases) = amd_owned_with_log(&log);
        let mut fake = event_fake(&bases, 48);
        let mut seen = vec![];
        let drain = drain_amdvi_dma_faults(&owner, &bases, &mut fake, &mut log, 8, |fault| seen.push(fault)).unwrap();
        assert_eq!(drain, AmdViFaultDrain { faults: 2, other: 1, overflowed: false, truncated: false });
        assert_eq!(fake.writes, vec![(AMDVI_REG_EVENT_LOG_HEAD, 48)]);
        assert_eq!(seen.len(), 2);
        let requester = PciFunction { segment: 1, bus: 0x40, device: 3, function: 1 };
        for (logged, address) in seen.iter().zip([0x1000, 0x3000]) {
            assert_eq!(logged.register_base(), AMD_BASE);
            assert_eq!((logged.fault().requester, logged.fault().domain_id, logged.fault().address), (requester, 5, address));
        }
    }

    #[test]
    fn drain_reports_overflow_and_stops_at_its_budget() {
        let _state = amdvi_state_guard();
        let mut page = AmdViEventPage::zeroed();
        let mut log = AmdViEventLog::new(&mut page, EVENT_PHYS, 1, 48).unwrap();
        for index in 0..3 {
            log.write_record_for_test(index * 16, io_page_fault_record(0x1000, 0x2060_0005));
        }
        let (owner, bases) = amd_owned_with_log(&log);
        let mut fake = event_fake(&bases, 48);
        fake.status = AMDVI_STATUS_EVENT_OVERFLOW;
        let mut count = 0;
        let drain = drain_amdvi_dma_faults(&owner, &bases, &mut fake, &mut log, 2, |_| count += 1).unwrap();
        assert_eq!((drain.faults, drain.overflowed, drain.truncated, count), (2, true, true, 2));
        assert_eq!(fake.writes, vec![(AMDVI_REG_EVENT_LOG_HEAD, 32)]);
    }

    #[test]
    fn drain_refuses_before_consuming_unless_the_log_is_the_one_this_owner_published() {
        let _state = amdvi_state_guard();
        let mut page = AmdViEventPage::zeroed();
        let mut log = AmdViEventLog::new(&mut page, EVENT_PHYS, 1, 48).unwrap();
        log.write_record_for_test(0, io_page_fault_record(0x1000, 0x2060_0005));
        let (mut owner, bases) = amd_owned_with_log(&log);
        let mut other_page = AmdViEventPage::zeroed();
        let mut other_log = AmdViEventLog::new(&mut other_page, EVENT_PHYS + 0x1000, 1, 48).unwrap();
        let mut other_segment_page = AmdViEventPage::zeroed();
        let mut other_segment = AmdViEventLog::new(&mut other_segment_page, EVENT_PHYS, 2, 48).unwrap();
        // (log choice, accessor base, live event-log base, tail, budget, expected)
        let cases = [
            (1, AMD_BASE, bases.event_log_base, 16, 8, IommuError::BasesVerificationFailed),
            (2, AMD_BASE, bases.event_log_base, 16, 8, IommuError::BasesVerificationFailed),
            (0, AMD_BASE + 0x1000, bases.event_log_base, 16, 8, IommuError::DeviceMismatch),
            (0, AMD_BASE, bases.event_log_base ^ 0x1000, 16, 8, IommuError::BasesVerificationFailed),
            (0, AMD_BASE, bases.event_log_base, 17, 8, IommuError::InvalidEventTail),
            (0, AMD_BASE, bases.event_log_base, 16, 0, IommuError::InvalidPollBudget),
        ];
        for (choice, base, live, tail, budget, expected) in cases {
            let target = match choice {
                0 => &mut log,
                1 => &mut other_log,
                _ => &mut other_segment,
            };
            let mut fake = EventFake { base, event_log_base: live, status: 0, tail, writes: vec![] };
            let mut count = 0;
            let result = drain_amdvi_dma_faults(&owner, &bases, &mut fake, target, budget, |_| count += 1);
            assert_eq!(result.err(), Some(expected));
            assert!(fake.writes.is_empty());
            assert_eq!(count, 0);
        }
        assert_eq!(log.head(), 0);
        // A revoked token refuses too, before any record is consumed.
        revoke_amdvi_bases_verified(&mut owner);
        let mut fake = event_fake(&bases, 16);
        let result = drain_amdvi_dma_faults(&owner, &bases, &mut fake, &mut log, 8, |_| {});
        assert_eq!(result.err(), Some(IommuError::BasesVerificationFailed));
        assert!(fake.writes.is_empty());
        assert_eq!(log.head(), 0);
    }

    /// VT-d primary fault recording registers (ADR-0182): CAP with
    /// FRO/NFR, FSTS with FRI/PPF/PFO and `frcd.len()` 128-bit records,
    /// modelled on QEMU 8.2.2 `vtd_mem_read`/`vtd_mem_write`.
    struct VtdFaultFake {
        base: u64,
        rtaddr: u64,
        cap: u64,
        fri: u32,
        pfo: bool,
        frcd: Vec<[u64; 2]>,
        record_reads: usize,
        writes: Vec<(u64, u32)>,
    }

    impl VtdFaultFake {
        const FRO: u64 = 0x220;

        fn new(base: u64, rtaddr: u64, records: usize) -> Self {
            Self {
                base,
                rtaddr,
                cap: ((Self::FRO / 16) << 24) | (((records as u64) - 1) << 40),
                fri: 0,
                pfo: false,
                frcd: vec![[0; 2]; records],
                record_reads: 0,
                writes: Vec::new(),
            }
        }

        fn log(&mut self, slot: usize, sid: u16, address: u64, read: bool, reason: u8, pasid: bool) {
            self.frcd[slot] = [
                address,
                VTD_FRCD_FAULT
                    | if read { VTD_FRCD_READ } else { 0 }
                    | (u64::from(reason) << VTD_FRCD_REASON_SHIFT)
                    | if pasid { VTD_FRCD_PASID_PRESENT } else { 0 }
                    | u64::from(sid),
            ];
        }

        fn record(&self, offset: u64) -> Option<(usize, u64)> {
            let rel = offset.checked_sub(Self::FRO)?;
            let slot = (rel / 16) as usize;
            (slot < self.frcd.len()).then_some((slot, rel % 16))
        }
    }

    impl IommuUnitRegisters for VtdFaultFake {
        fn register_base(&self) -> u64 {
            self.base
        }

        fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
            match offset {
                VTD_REG_FSTS => {
                    let ppf = self.frcd.iter().any(|r| r[1] & VTD_FRCD_FAULT != 0);
                    Ok((self.fri << VTD_FSTS_FRI_SHIFT)
                        | if ppf { VTD_FSTS_PPF } else { 0 }
                        | if self.pfo { VTD_FSTS_PFO } else { 0 })
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
            self.writes.push((offset, value));
            if offset == VTD_REG_FSTS {
                if value & VTD_FSTS_PFO != 0 {
                    self.pfo = false;
                }
                return Ok(());
            }
            match self.record(offset) {
                Some((slot, 12)) => {
                    if value & VTD_FRCD_CLEAR_FAULT_DWORD != 0 {
                        self.frcd[slot][1] &= !VTD_FRCD_FAULT;
                    }
                    Ok(())
                }
                _ => Err(IommuError::RegisterOutOfRange),
            }
        }

        fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
            match offset {
                VTD_REG_RTADDR => Ok(self.rtaddr),
                VTD_REG_CAP => Ok(self.cap),
                _ => match self.record(offset) {
                    Some((slot, 0)) => {
                        self.record_reads += 1;
                        Ok(self.frcd[slot][0])
                    }
                    Some((slot, 8)) => {
                        self.record_reads += 1;
                        Ok(self.frcd[slot][1])
                    }
                    _ => Err(IommuError::RegisterOutOfRange),
                },
            }
        }

        fn write64(&mut self, _offset: u64, _value: u64) -> Result<(), IommuError> {
            Err(IommuError::RegisterOutOfRange)
        }
    }

    fn vtd_fault_unit(base: u64) -> (VtdUnitOwner, VtdRootTableVerified) {
        // A non-zero segment: the record's 16-bit SID carries none, so the
        // minted requester's segment must come from the owned unit.
        let unit = DeclaredUnit { segment: 2, ..declared_vtd(base) };
        let mut publisher = FakeUnitRegisters::vtd(base, 0, None);
        vtd_owned_published(&mut publisher, unit, 0x30_000)
    }

    #[test]
    fn vtd_fault_drain_mints_each_logged_record_once_from_fri_with_wrap() {
        let _state = amdvi_state_guard();
        let (owner, root) = vtd_fault_unit(0xfedb_0000);
        let mut fake = VtdFaultFake::new(0xfedb_0000, 0x30_000, 4);
        fake.fri = 3;
        fake.log(3, 0x03f9, 0x4321, true, 6, false); // 03:1f.1, read
        fake.log(0, 0x0102, 0x8000, false, 5, false); // 01:00.2, write
        fake.log(1, 0x0200, 0x9000, true, 2, true); // PASID request
        let mut seen = Vec::new();
        let drain = drain_vtd_dma_faults(&owner, &root, &mut fake, 8, |f| seen.push(f)).unwrap();
        assert_eq!(drain, VtdFaultDrain { faults: 2, other: 1, overflowed: false, truncated: false });
        assert_eq!(seen.len(), 2);
        let first = &seen[0];
        assert_eq!(
            first.requester(),
            PciFunction { segment: 2, bus: 3, device: 0x1f, function: 1 }
        );
        assert_eq!((first.address(), first.access(), first.reason()), (0x4000, DmaAccess::DeviceRead, 6));
        assert_eq!(first.register_base(), 0xfedb_0000);
        let second = &seen[1];
        assert_eq!(
            second.requester(),
            PciFunction { segment: 2, bus: 1, device: 0, function: 2 }
        );
        assert_eq!((second.address(), second.access(), second.reason()), (0x8000, DmaAccess::DeviceWrite, 5));
        // Each consumed record is cleared with the dword Linux writes; the
        // empty slot 2 ends the walk; no overflow, so FSTS is untouched.
        assert_eq!(
            fake.writes,
            vec![(0x220 + 3 * 16 + 12, 1 << 31), (0x220 + 12, 1 << 31), (0x220 + 16 + 12, 1 << 31)]
        );
        assert!(fake.frcd.iter().all(|r| r[1] & VTD_FRCD_FAULT == 0));
        // Nothing pending: FSTS.PPF is clear, so a second drain reads no
        // record register and mints nothing.
        let reads = fake.record_reads;
        let again = drain_vtd_dma_faults(&owner, &root, &mut fake, 8, |_| panic!("re-minted")).unwrap();
        assert_eq!(again, VtdFaultDrain::default());
        assert_eq!(fake.record_reads, reads);
    }

    #[test]
    fn vtd_fault_drain_stops_at_its_budget_and_clears_overflow() {
        let _state = amdvi_state_guard();
        let (owner, root) = vtd_fault_unit(0xfedc_0000);
        let mut fake = VtdFaultFake::new(0xfedc_0000, 0x30_000, 2);
        fake.log(0, 0x0008, 0x1000, false, 1, false);
        fake.log(1, 0x0010, 0x2000, false, 1, false);
        fake.pfo = true;
        let mut seen = 0;
        let drain = drain_vtd_dma_faults(&owner, &root, &mut fake, 1, |_| seen += 1).unwrap();
        assert_eq!(drain, VtdFaultDrain { faults: 1, other: 0, overflowed: true, truncated: true });
        assert_eq!(seen, 1);
        assert_eq!(fake.frcd[1][1] & VTD_FRCD_FAULT, VTD_FRCD_FAULT);
        assert_eq!(fake.writes, vec![(0x220 + 12, 1 << 31), (VTD_REG_FSTS, VTD_FSTS_PFO)]);
        assert!(!fake.pfo);
    }

    #[test]
    fn vtd_fault_drain_refuses_unbound_or_implausible_units_before_touching_records() {
        let _state = amdvi_state_guard();
        let (owner, root) = vtd_fault_unit(0xfedd_0000);
        let fresh = || {
            let mut fake = VtdFaultFake::new(0xfedd_0000, 0x30_000, 1);
            fake.log(0, 0x0008, 0x1000, false, 1, false);
            fake
        };
        let never = |_: VtdLoggedFault| panic!("minted");
        let mut fake = fresh();
        assert_eq!(drain_vtd_dma_faults(&owner, &root, &mut fake, 0, never).err(), Some(IommuError::InvalidPollBudget));
        let mut fake = VtdFaultFake { base: 0xfede_0000, ..fresh() };
        assert_eq!(drain_vtd_dma_faults(&owner, &root, &mut fake, 4, never).err(), Some(IommuError::DeviceMismatch));
        let mut fake = VtdFaultFake { rtaddr: 0x31_000, ..fresh() };
        assert_eq!(
            drain_vtd_dma_faults(&owner, &root, &mut fake, 4, never).err(),
            Some(IommuError::BasesVerificationFailed)
        );
        let mut fake = VtdFaultFake { cap: u64::MAX, ..fresh() };
        assert_eq!(
            drain_vtd_dma_faults(&owner, &root, &mut fake, 4, never).err(),
            Some(IommuError::UnresponsiveRegisters)
        );
        // FRO inside the architectural register block, or a record array
        // past the 4 KiB page, is not a fault recording layout.
        let mut fake = VtdFaultFake { cap: (0x8 << 24), ..fresh() };
        assert_eq!(drain_vtd_dma_faults(&owner, &root, &mut fake, 4, never).err(), Some(IommuError::DeviceMismatch));
        let mut fake = VtdFaultFake { cap: (0xff << 24) | (0xff << 40), ..fresh() };
        assert_eq!(drain_vtd_dma_faults(&owner, &root, &mut fake, 4, never).err(), Some(IommuError::DeviceMismatch));
        let mut fake = VtdFaultFake { fri: 1, ..fresh() };
        assert_eq!(drain_vtd_dma_faults(&owner, &root, &mut fake, 4, never).err(), Some(IommuError::DeviceMismatch));
        let mut fake = fresh();
        let (other_owner, other_root) = vtd_fault_unit(0xfedf_0000);
        assert_eq!(
            drain_vtd_dma_faults(&owner, &other_root, &mut fake, 4, never).err(),
            Some(IommuError::DeviceMismatch)
        );
        drop(other_owner);
        assert!(fake.writes.is_empty());
        assert_eq!(fake.frcd[0][1] & VTD_FRCD_FAULT, VTD_FRCD_FAULT);
    }
}
