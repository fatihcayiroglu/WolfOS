//! Device-bound DMA mapping state and invalidation completion contract.
//!
//! This is software policy: it does not allocate page tables or issue
//! VT-d/AMD-Vi commands itself. A completion is accepted only with sealed
//! backend evidence minted for that exact pending request (ADR-0140), so a
//! caller cannot complete a publish or revoke on its own word.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::acpi_tables::{TranslatedEndpoint, TranslationClaim};
use crate::iommu_backend::{AmdViDomainDetached, AmdViDomainInvalidated};
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
use crate::iommu_backend::{VtdDomainDetached, VtdDomainIotlbFlushed};

const PAGE_SIZE: u64 = 4096;
static NEXT_DOMAIN_INSTANCE: AtomicU64 = AtomicU64::new(1);
static NEXT_ALLOCATOR: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DmaError {
    InvalidDevice,
    InvalidDomain,
    UnsupportedAddressWidth,
    InvalidRange,
    InvalidPermissions,
    MappingTableFull,
    MappingConflict,
    StaleMapping,
    DeviceQuarantined,
    InvalidationOutOfOrder,
    GenerationExhausted,
    /// The IOMMU unit register base is zero or not page aligned.
    InvalidUnit,
    /// Every domain id of this allocator is leased or retired unsafely.
    DomainIdsExhausted,
    /// The domain still holds a mapping that was not revoked through
    /// flush evidence, so its id may still tag IOTLB entries.
    MappingsOutstanding,
    /// A retired id was returned to an allocator that did not lease it.
    ForeignDomainId,
    /// A retired id was returned without evidence that its device was
    /// detached from it on its unit and the unit's caches flushed
    /// (ADR-0156), so a stale context entry could still tag the id.
    DomainNotDetached,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PciDevice {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl PciDevice {
    fn is_valid(self) -> bool {
        self.device < 32 && self.function < 8
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaPermissions {
    pub device_read: bool,
    pub device_write: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DmaAccess {
    DeviceRead,
    DeviceWrite,
}

/// Only the domain's fault recorder tests build fault reports today: no
/// hardware fault record is decoded into one yet (ADR-0327).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum DmaFaultReason {
    TranslationMiss,
    ReadPermission,
    WritePermission,
    MalformedRequest,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct DmaFaultObservation {
    pub iova: u64,
    pub access: DmaAccess,
    pub reason: DmaFaultReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MappingState {
    PendingMap,
    FailedMap,
    Active,
    PendingUnmap,
    FailedUnmap,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Mapping {
    state: MappingState,
    generation: u64,
    attempt: u64,
    iova_base: u64,
    physical_base: u64,
    length: u64,
    permissions: DmaPermissions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidationKind {
    PublishMapping,
    RevokeMapping,
}

/// Which IOMMU family translates a domain's endpoint, from the firmware
/// claim that resolved it (ADR-0152).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IommuFamily {
    IntelVtd,
    AmdVi,
}

/// Sealed backend proof that one exact request's invalidation completed.
/// Each variant is minted only by its family's producer.
#[derive(Debug, Eq, PartialEq)]
pub enum InvalidationEvidence {
    /// A completed VT-d domain IOTLB flush (ADR-0140).
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    Vtd(VtdDomainIotlbFlushed),
    /// A completed AMD-Vi domain INVALIDATE_IOMMU_PAGES plus
    /// COMPLETION_WAIT (ADR-0152).
    AmdVi(AmdViDomainInvalidated),
}

impl InvalidationEvidence {
    const fn family(&self) -> IommuFamily {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::Vtd(_) => IommuFamily::IntelVtd,
            Self::AmdVi(_) => IommuFamily::AmdVi,
        }
    }

    const fn request(&self) -> InvalidationRequest {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::Vtd(evidence) => evidence.request(),
            Self::AmdVi(evidence) => evidence.request(),
        }
    }

    const fn register_base(&self) -> u64 {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::Vtd(evidence) => evidence.register_base(),
            Self::AmdVi(evidence) => evidence.register_base(),
        }
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl From<VtdDomainIotlbFlushed> for InvalidationEvidence {
    fn from(evidence: VtdDomainIotlbFlushed) -> Self {
        Self::Vtd(evidence)
    }
}

impl From<AmdViDomainInvalidated> for InvalidationEvidence {
    fn from(evidence: AmdViDomainInvalidated) -> Self {
        Self::AmdVi(evidence)
    }
}

/// What a detach producer must take off the hardware before a retired
/// domain id may be handed out again (ADR-0156): the one device the
/// retired domain translated, its unit and IOMMU family, the id, and
/// the retirement it belongs to. Only [`RetiredDomainId::detach_target`]
/// builds one, so a producer can be asked to detach exactly what was
/// retired and nothing a caller merely names. A live domain also reports
/// its own target ([`DmaDomain::detach_target`]) so a driver supervisor
/// can bind the domain it attached to the release receipt it later
/// requires (ADR-0158).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DetachTarget {
    allocator: u64,
    instance: u64,
    unit_base: u64,
    family: IommuFamily,
    device: PciDevice,
    domain_id: u16,
}

impl DetachTarget {
    pub const fn unit_base(&self) -> u64 {
        self.unit_base
    }

    pub const fn family(&self) -> IommuFamily {
        self.family
    }

    pub const fn device(&self) -> PciDevice {
        self.device
    }

    pub const fn domain_id(&self) -> u16 {
        self.domain_id
    }

    /// Host-test fixture for backend producer tests.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(
        unit_base: u64,
        family: IommuFamily,
        device: PciDevice,
        domain_id: u16,
    ) -> Self {
        Self { allocator: 0, instance: 0, unit_base, family, device, domain_id }
    }
}

/// Sealed receipt that a retired domain id went back to its allocator
/// with detach evidence for exactly that retirement (ADR-0156, ADR-0158).
/// Not `Clone` or `Copy`; the only production constructor is
/// [`DomainIdAllocator::release`]. A driver supervisor consumes it to
/// complete the DMA step of a teardown.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct DomainIdReleased {
    target: DetachTarget,
}

impl DomainIdReleased {
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof, amdvi_driver_proof))]
    pub const fn target(&self) -> DetachTarget {
        self.target
    }

    /// Host-test fixture for supervisor tests.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(target: DetachTarget) -> Self {
        Self { target }
    }
}

/// Sealed backend proof that a retired domain's device no longer
/// reaches the id and that the unit's caches were flushed afterwards
/// (ADR-0156). Each variant is minted only by its family's producer.
#[derive(Debug, Eq, PartialEq)]
pub enum DetachEvidence {
    /// VT-d: context entry cleared, global context-cache invalidation
    /// and domain-selective IOTLB flush completed.
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    Vtd(VtdDomainDetached),
    /// AMD-Vi: device-table entry set to block, INVALIDATE_DEVTAB_ENTRY
    /// and domain INVALIDATE_IOMMU_PAGES completed by COMPLETION_WAIT.
    AmdVi(AmdViDomainDetached),
}

impl DetachEvidence {
    const fn family(&self) -> IommuFamily {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::Vtd(_) => IommuFamily::IntelVtd,
            Self::AmdVi(_) => IommuFamily::AmdVi,
        }
    }

    const fn target(&self) -> DetachTarget {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::Vtd(evidence) => evidence.target(),
            Self::AmdVi(evidence) => evidence.target(),
        }
    }

    const fn register_base(&self) -> u64 {
        match self {
            #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
            Self::Vtd(evidence) => evidence.register_base(),
            Self::AmdVi(evidence) => evidence.register_base(),
        }
    }
}

#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
impl From<VtdDomainDetached> for DetachEvidence {
    fn from(evidence: VtdDomainDetached) -> Self {
        Self::Vtd(evidence)
    }
}

impl From<AmdViDomainDetached> for DetachEvidence {
    fn from(evidence: AmdViDomainDetached) -> Self {
        Self::AmdVi(evidence)
    }
}

/// Opaque request for a backend to publish or revoke one device/domain range.
/// Its fields cannot be forged outside this module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidationRequest {
    kind: InvalidationKind,
    family: IommuFamily,
    device: PciDevice,
    domain_id: u16,
    domain_instance: u64,
    unit_base: u64,
    iova_base: u64,
    physical_base: u64,
    length: u64,
    permissions: DmaPermissions,
    slot: usize,
    generation: u64,
    attempt: u64,
}

impl InvalidationRequest {
    pub const fn kind(self) -> InvalidationKind {
        self.kind
    }

    /// The IOMMU family of the domain that issued the request (ADR-0153).
    pub const fn family(self) -> IommuFamily {
        self.family
    }

    pub const fn device(self) -> PciDevice {
        self.device
    }

    pub const fn domain_id(self) -> u16 {
        self.domain_id
    }

    /// Register base of the IOMMU unit that translates this device
    /// (ADR-0141). Only a flush on this unit can complete the request.
    pub const fn unit_base(self) -> u64 {
        self.unit_base
    }

    pub const fn range(self) -> (u64, u64) {
        (self.iova_base, self.length)
    }

    pub const fn physical_base(self) -> u64 {
        self.physical_base
    }

    pub const fn permissions(self) -> DmaPermissions {
        self.permissions
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DomainIdSlot {
    Free,
    Leased,
}

/// Domain ids of one IOMMU unit (ADR-0142). An id is leased to exactly
/// one [`DmaDomain`] and returns only as a [`RetiredDomainId`], which a
/// domain yields only when every mapping it ever published was revoked
/// through flush evidence. A domain dropped without retiring keeps its
/// id leased forever: the id may still tag IOTLB entries, so it is
/// never handed to another device.
#[derive(Debug)]
pub struct DomainIdAllocator<const N: usize> {
    allocator: u64,
    unit_base: u64,
    first_id: u16,
    slots: [DomainIdSlot; N],
}

/// One leased domain id, bound to its allocator and unit. Neither
/// `Clone` nor `Copy`; [`DmaDomain::new`] consumes it.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct DomainIdLease {
    allocator: u64,
    unit_base: u64,
    domain_id: u16,
}

impl DomainIdLease {
    #[cfg(any(test, feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub const fn domain_id(&self) -> u16 {
        self.domain_id
    }

    #[cfg(test)]
    pub const fn unit_base(&self) -> u64 {
        self.unit_base
    }

    /// Host-test fixture for tests of the mapping state machine.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(unit_base: u64, domain_id: u16) -> Self {
        Self { allocator: 0, unit_base, domain_id }
    }
}

/// Proof that a domain retired with no mapping outstanding. Only
/// [`DmaDomain::retire`] constructs it; only the allocator that leased
/// the id accepts it, and only together with detach evidence for it.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct RetiredDomainId {
    allocator: u64,
    instance: u64,
    unit_base: u64,
    family: IommuFamily,
    device: PciDevice,
    domain_id: u16,
}

impl RetiredDomainId {
    #[cfg(any(test, feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub const fn domain_id(&self) -> u16 {
        self.domain_id
    }

    /// The device, unit and id a detach producer must clear for this
    /// retirement (ADR-0156).
    pub const fn detach_target(&self) -> DetachTarget {
        DetachTarget {
            allocator: self.allocator,
            instance: self.instance,
            unit_base: self.unit_base,
            family: self.family,
            device: self.device,
            domain_id: self.domain_id,
        }
    }
}

impl<const N: usize> DomainIdAllocator<N> {
    /// Ids `first_id .. first_id + N` of the unit at `unit_base`.
    /// Id 0 is never handed out.
    pub fn new(unit_base: u64, first_id: u16) -> Result<Self, DmaError> {
        if unit_base == 0 || unit_base & (PAGE_SIZE - 1) != 0 {
            return Err(DmaError::InvalidUnit);
        }
        let count = u16::try_from(N).map_err(|_| DmaError::InvalidDomain)?;
        if first_id == 0 || N == 0 || first_id.checked_add(count - 1).is_none() {
            return Err(DmaError::InvalidDomain);
        }
        let mut allocator = NEXT_ALLOCATOR.load(Ordering::Relaxed);
        loop {
            let next = allocator.checked_add(1).ok_or(DmaError::GenerationExhausted)?;
            match NEXT_ALLOCATOR.compare_exchange_weak(
                allocator, next, Ordering::Relaxed, Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => allocator = current,
            }
        }
        Ok(Self { allocator, unit_base, first_id, slots: [DomainIdSlot::Free; N] })
    }

    pub fn allocate(&mut self) -> Result<DomainIdLease, DmaError> {
        let index = self
            .slots
            .iter()
            .position(|slot| *slot == DomainIdSlot::Free)
            .ok_or(DmaError::DomainIdsExhausted)?;
        self.slots[index] = DomainIdSlot::Leased;
        Ok(DomainIdLease {
            allocator: self.allocator,
            unit_base: self.unit_base,
            domain_id: self.first_id + index as u16,
        })
    }

    /// Return a retired id. Refused (and left leased) unless it was
    /// leased by this allocator on this unit and is still leased, and
    /// `detached` is sealed evidence, minted for this very retirement on
    /// this unit by the family's producer, that the retired device no
    /// longer reaches the id and the unit's context and translation
    /// caches were flushed afterwards (ADR-0156). Without it a cached
    /// context entry could still tag the id, and the next device leased
    /// it would share that device's cached translations.
    pub fn release(
        &mut self,
        retired: RetiredDomainId,
        detached: impl Into<DetachEvidence>,
    ) -> Result<DomainIdReleased, DmaError> {
        if retired.allocator != self.allocator || retired.unit_base != self.unit_base {
            return Err(DmaError::ForeignDomainId);
        }
        let detached = detached.into();
        if detached.target() != retired.detach_target()
            || detached.family() != retired.family
            || detached.register_base() != self.unit_base
        {
            return Err(DmaError::DomainNotDetached);
        }
        let index = usize::from(retired.domain_id.wrapping_sub(self.first_id));
        match self.slots.get(index) {
            Some(DomainIdSlot::Leased) if retired.domain_id >= self.first_id => {
                self.slots[index] = DomainIdSlot::Free;
                Ok(DomainIdReleased { target: retired.detach_target() })
            }
            _ => Err(DmaError::ForeignDomainId),
        }
    }

    #[cfg(test)]
    pub fn leased(&self) -> usize {
        self.slots.iter().filter(|slot| **slot == DomainIdSlot::Leased).count()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaMappingLease {
    device: PciDevice,
    domain_id: u16,
    domain_instance: u64,
    slot: usize,
    generation: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub enum InvalidationCompletion {
    Published,
    Revoked(RevokedDmaRange),
}

/// A record of completed revocation for the owned backing range. The owner
/// must still verify device quiescence before releasing pinned memory.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct RevokedDmaRange {
    physical_base: u64,
    length: u64,
}

impl RevokedDmaRange {
    pub fn into_physical_range(self) -> (u64, u64) {
        (self.physical_base, self.length)
    }
}

/// A bounded mapping ledger for one PCI function and one IOMMU domain.
///
/// The caller must serialize access. Physical frames must already be owned
/// and pinned by the caller. A mapping is unusable until its publication
/// invalidation is recorded complete, and an unmap retains the slot until its
/// revocation invalidation is recorded complete. Leases and requests belong
/// to one ledger lifetime, even when the same hardware domain ID is reused.
#[derive(Debug)]
pub struct DmaDomain<const N: usize> {
    device: PciDevice,
    domain_id: u16,
    allocator: u64,
    instance: u64,
    unit_base: u64,
    family: IommuFamily,
    address_width: u8,
    mappings: [Option<Mapping>; N],
    next_generation: u64,
    #[cfg(test)]
    quarantine_fault: Option<DmaFaultObservation>,
    invalidation_failed: bool,
}

impl<const N: usize> DmaDomain<N> {
    /// `lease` names the domain id and the IOMMU unit whose firmware
    /// scope covers `device` (ADR-0141, ADR-0142): completions are
    /// accepted only with flush evidence minted on that unit, and the id
    /// returns to its allocator only through [`Self::retire`].
    /// Build a domain for one firmware-resolved endpoint (ADR-0143).
    /// The lease must come from the unit the DMAR resolution says
    /// translates the endpoint; a domain is never bound to a unit or a
    /// device the caller merely names.
    pub fn new(
        endpoint: &TranslatedEndpoint,
        lease: DomainIdLease,
        address_width: u8,
    ) -> Result<Self, DmaError> {
        let DomainIdLease { allocator, unit_base, domain_id } = lease;
        if unit_base != endpoint.unit_base() {
            return Err(DmaError::InvalidUnit);
        }
        let device = PciDevice {
            segment: endpoint.segment(),
            bus: endpoint.bus(),
            device: endpoint.device(),
            function: endpoint.function(),
        };
        if !device.is_valid() {
            return Err(DmaError::InvalidDevice);
        }
        if unit_base == 0 || unit_base & (PAGE_SIZE - 1) != 0 {
            return Err(DmaError::InvalidUnit);
        }
        if domain_id == 0 {
            return Err(DmaError::InvalidDomain);
        }
        if !(32..=64).contains(&address_width) {
            return Err(DmaError::UnsupportedAddressWidth);
        }
        let family = match endpoint.claim() {
            TranslationClaim::DmarEndpoint | TranslationClaim::DmarIncludeAll => {
                IommuFamily::IntelVtd
            }
            #[cfg(any(test, protected_desktop))]
            TranslationClaim::DmarSubHierarchy => {
                IommuFamily::IntelVtd
            }
            TranslationClaim::IvrsSpecific | TranslationClaim::IvrsAll => IommuFamily::AmdVi,
        };
        // Instances only identify objects. They do not publish mappings or
        // replace the caller's serialization and hardware invalidation.
        let instance = NEXT_DOMAIN_INSTANCE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| DmaError::GenerationExhausted)?;
        Ok(Self {
            device,
            domain_id,
            allocator,
            instance,
            unit_base,
            family,
            address_width,
            mappings: [None; N],
            next_generation: 1,
            #[cfg(test)]
            quarantine_fault: None,
            invalidation_failed: false,
        })
    }

    /// Record a fault report for this exact device and permanently refuse
    /// further policy mappings. This is not a hardware isolation action:
    /// callers must still quiesce/reset the device and prove invalidation.
    #[cfg(test)]
    pub fn record_fault(
        &mut self,
        device: PciDevice,
        fault: DmaFaultObservation,
    ) -> Result<(), DmaError> {
        if device != self.device {
            return Err(DmaError::InvalidDevice);
        }
        if self.quarantine_fault.is_none() {
            self.quarantine_fault = Some(fault);
        }
        Ok(())
    }

    #[cfg(test)]
    pub const fn quarantine_fault(&self) -> Option<DmaFaultObservation> {
        self.quarantine_fault
    }

    fn is_quarantined(&self) -> bool {
        // Only a recorded fault report or a failed invalidation
        // quarantines; outside tests nothing records a report yet.
        #[cfg(test)]
        if self.quarantine_fault.is_some() {
            return true;
        }
        self.invalidation_failed
    }

    fn max_address(&self) -> u64 {
        if self.address_width == 64 {
            u64::MAX
        } else {
            (1_u64 << self.address_width) - 1
        }
    }

    fn range_end(&self, base: u64, length: u64) -> Result<u64, DmaError> {
        if length == 0 || base % PAGE_SIZE != 0 || length % PAGE_SIZE != 0 {
            return Err(DmaError::InvalidRange);
        }
        let end = base.checked_add(length).ok_or(DmaError::InvalidRange)?;
        if end - 1 > self.max_address() {
            return Err(DmaError::InvalidRange);
        }
        Ok(end)
    }

    fn overlaps(a_base: u64, a_end: u64, b_base: u64, b_end: u64) -> bool {
        a_base < b_end && b_base < a_end
    }

    fn invalidation(
        &self,
        slot: usize,
        mapping: Mapping,
        kind: InvalidationKind,
    ) -> InvalidationRequest {
        InvalidationRequest {
            kind,
            family: self.family,
            device: self.device,
            domain_id: self.domain_id,
            domain_instance: self.instance,
            unit_base: self.unit_base,
            iova_base: mapping.iova_base,
            physical_base: mapping.physical_base,
            length: mapping.length,
            permissions: mapping.permissions,
            slot,
            generation: mapping.generation,
            attempt: mapping.attempt,
        }
    }

    pub fn map(
        &mut self,
        iova_base: u64,
        physical_base: u64,
        length: u64,
        permissions: DmaPermissions,
    ) -> Result<(DmaMappingLease, InvalidationRequest), DmaError> {
        if self.is_quarantined() {
            return Err(DmaError::DeviceQuarantined);
        }
        if !permissions.device_read && !permissions.device_write {
            return Err(DmaError::InvalidPermissions);
        }
        if physical_base == 0 {
            return Err(DmaError::InvalidRange);
        }
        let iova_end = self.range_end(iova_base, length)?;
        let physical_end = self.range_end(physical_base, length)?;
        if self.mappings.iter().flatten().any(|mapping| {
            let existing_iova_end = mapping.iova_base + mapping.length;
            let existing_physical_end = mapping.physical_base + mapping.length;
            Self::overlaps(iova_base, iova_end, mapping.iova_base, existing_iova_end)
                || Self::overlaps(
                    physical_base,
                    physical_end,
                    mapping.physical_base,
                    existing_physical_end,
                )
        }) {
            return Err(DmaError::MappingConflict);
        }
        let slot = self
            .mappings
            .iter()
            .position(Option::is_none)
            .ok_or(DmaError::MappingTableFull)?;
        let next_generation = self
            .next_generation
            .checked_add(1)
            .ok_or(DmaError::GenerationExhausted)?;
        let mapping = Mapping {
            state: MappingState::PendingMap,
            generation: self.next_generation,
            attempt: 0,
            iova_base,
            physical_base,
            length,
            permissions,
        };
        let lease = DmaMappingLease {
            device: self.device,
            domain_id: self.domain_id,
            domain_instance: self.instance,
            slot,
            generation: mapping.generation,
        };
        self.mappings[slot] = Some(mapping);
        self.next_generation = next_generation;
        Ok((
            lease,
            self.invalidation(slot, mapping, InvalidationKind::PublishMapping),
        ))
    }

    /// Start revocation or retry it after a backend failure. The serialized
    /// backend must retire outstanding operations and verify that the
    /// translation is cleared before the range or frames can be reused.
    pub fn unmap(&mut self, lease: DmaMappingLease) -> Result<InvalidationRequest, DmaError> {
        if lease.device != self.device
            || lease.domain_id != self.domain_id
            || lease.domain_instance != self.instance
        {
            return Err(DmaError::StaleMapping);
        }
        let mapping = {
            let Some(mapping) = self.mappings.get_mut(lease.slot).and_then(Option::as_mut) else {
                return Err(DmaError::StaleMapping);
            };
            if mapping.generation != lease.generation || mapping.state == MappingState::PendingUnmap
            {
                return Err(DmaError::StaleMapping);
            }
            mapping.attempt = mapping.attempt.checked_add(1).ok_or(DmaError::GenerationExhausted)?;
            mapping.state = MappingState::PendingUnmap;
            *mapping
        };
        Ok(self.invalidation(lease.slot, mapping, InvalidationKind::RevokeMapping))
    }

    fn pending_mapping(&self, request: InvalidationRequest) -> Result<Mapping, DmaError> {
        let mapping = self.mappings.get(request.slot).copied().flatten()
            .ok_or(DmaError::InvalidationOutOfOrder)?;
        let state = match request.kind {
            InvalidationKind::PublishMapping => MappingState::PendingMap,
            InvalidationKind::RevokeMapping => MappingState::PendingUnmap,
        };
        if mapping.state != state || self.invalidation(request.slot, mapping, request.kind) != request {
            return Err(DmaError::InvalidationOutOfOrder);
        }
        Ok(mapping)
    }

    /// Record completion of one pending publish or revoke. The only
    /// accepted proof is sealed backend evidence minted for this exact
    /// request after it was issued (a completed VT-d domain IOTLB flush,
    /// ADR-0140); the evidence is consumed, so one flush completes one
    /// request. Evidence for any other request, attempt, domain or domain
    /// instance is refused as out of order and leaves the state unchanged.
    pub fn record_invalidation_complete(
        &mut self,
        evidence: impl Into<InvalidationEvidence>,
    ) -> Result<InvalidationCompletion, DmaError> {
        let evidence = evidence.into();
        let request = evidence.request();
        // Defense in depth: pending_mapping's exact request match already
        // covers the domain id and the unit carried in the request; the
        // evidence's own unit and IOMMU family must be this domain's too
        // (ADR-0152: an AMD-Vi completion never completes a VT-d domain).
        if request.domain_id != self.domain_id
            || evidence.register_base() != self.unit_base
            || evidence.family() != self.family
        {
            return Err(DmaError::InvalidationOutOfOrder);
        }
        let mut mapping = self.pending_mapping(request)?;
        match request.kind {
            InvalidationKind::PublishMapping => {
                if self.is_quarantined() {
                    return Err(DmaError::DeviceQuarantined);
                }
                mapping.state = MappingState::Active;
                self.mappings[request.slot] = Some(mapping);
                Ok(InvalidationCompletion::Published)
            }
            InvalidationKind::RevokeMapping => {
                self.mappings[request.slot] = None;
                Ok(InvalidationCompletion::Revoked(RevokedDmaRange {
                    physical_base: mapping.physical_base,
                    length: mapping.length,
                }))
            }
        }
    }

    /// Keep the range reserved and deny domain access after uncertain
    /// invalidation. Cleanup must quiesce the device and obtain a fresh
    /// revocation completion. A late completion for this attempt is rejected.
    pub fn record_invalidation_failed(&mut self, request: InvalidationRequest) -> Result<(), DmaError> {
        let mut mapping = self.pending_mapping(request)?;
        mapping.state = match request.kind {
            InvalidationKind::PublishMapping => MappingState::FailedMap,
            InvalidationKind::RevokeMapping => MappingState::FailedUnmap,
        };
        self.mappings[request.slot] = Some(mapping);
        self.invalidation_failed = true;
        Ok(())
    }

    /// The device, unit, family, id and instance this domain is, as a
    /// detach of its retirement would name them (ADR-0158).
    #[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
    pub const fn detach_target(&self) -> DetachTarget {
        DetachTarget {
            allocator: self.allocator,
            instance: self.instance,
            unit_base: self.unit_base,
            family: self.family,
            device: self.device,
            domain_id: self.domain_id,
        }
    }

    /// Give the domain id back once no mapping is outstanding: every
    /// mapping ever published was revoked and its revocation completed
    /// with flush evidence (pending, active and failed mappings all
    /// count as outstanding). Refused domains are returned unchanged.
    pub fn retire(self) -> Result<RetiredDomainId, (Self, DmaError)> {
        if self.mappings.iter().any(Option::is_some) {
            return Err((self, DmaError::MappingsOutstanding));
        }
        Ok(RetiredDomainId {
            allocator: self.allocator,
            instance: self.instance,
            unit_base: self.unit_base,
            family: self.family,
            device: self.device,
            domain_id: self.domain_id,
        })
    }

    pub fn permits_access(
        &self,
        device: PciDevice,
        iova: u64,
        length: u64,
        access: DmaAccess,
    ) -> bool {
        if device != self.device || length == 0 || self.is_quarantined() {
            return false;
        }
        let Some(end) = iova.checked_add(length) else {
            return false;
        };
        self.mappings.iter().flatten().any(|mapping| {
            if mapping.state != MappingState::Active {
                return false;
            }
            let mapping_end = mapping.iova_base + mapping.length;
            let permitted = match access {
                DmaAccess::DeviceRead => mapping.permissions.device_read,
                DmaAccess::DeviceWrite => mapping.permissions.device_write,
            };
            permitted && iova >= mapping.iova_base && end <= mapping_end
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Host tests exercise the policy state machine without a register
    /// model; the backend's own tests cover how the evidence is minted.
    fn flushed(request: InvalidationRequest) -> VtdDomainIotlbFlushed {
        VtdDomainIotlbFlushed::host_test_fixture(request, request.unit_base())
    }

    /// Detach evidence for exactly this retirement (ADR-0156).
    fn detached(retired: &RetiredDomainId) -> VtdDomainDetached {
        let target = retired.detach_target();
        VtdDomainDetached::host_test_fixture(target, target.unit_base())
    }

    const UNIT: u64 = 0xfed9_0000;

    #[test]
    fn completion_evidence_for_another_domain_is_refused_and_changes_nothing() {
        let mut ours = DmaDomain::<2>::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 7), 48).unwrap();
        let mut other_id = DmaDomain::<2>::new(&at(DEVICE_B, UNIT), DomainIdLease::host_test_fixture(UNIT, 8), 48).unwrap();
        let mut same_id = DmaDomain::<2>::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 7), 48).unwrap();
        let (_lease, publish) = ours.map(0x1000, 0x20_000, PAGE_SIZE, READ_WRITE).unwrap();
        let (_, foreign) = other_id.map(0x1000, 0x20_000, PAGE_SIZE, READ_WRITE).unwrap();
        let (_, twin) = same_id.map(0x1000, 0x20_000, PAGE_SIZE, READ_WRITE).unwrap();

        // A flush proven for domain 8, or for another instance that
        // reuses domain id 7 with the same range, completes nothing here.
        for evidence in [foreign, twin] {
            assert_eq!(
                ours.record_invalidation_complete(flushed(evidence)),
                Err(DmaError::InvalidationOutOfOrder),
            );
            assert!(!ours.permits_access(DEVICE_A, 0x1000, PAGE_SIZE, DmaAccess::DeviceRead));
            assert!(!ours.is_quarantined());
        }
        // The request is still pending and its own evidence completes it.
        assert_eq!(
            ours.record_invalidation_complete(flushed(publish)),
            Ok(InvalidationCompletion::Published),
        );
        assert!(ours.permits_access(DEVICE_A, 0x1000, PAGE_SIZE, DmaAccess::DeviceRead));
    }

    const DEVICE_A: PciDevice = PciDevice {
        segment: 0,
        bus: 0,
        device: 2,
        function: 0,
    };
    const DEVICE_B: PciDevice = PciDevice {
        segment: 0,
        bus: 0,
        device: 3,
        function: 0,
    };

    fn at(device: PciDevice, unit: u64) -> TranslatedEndpoint {
        TranslatedEndpoint::host_test_fixture(
            device.segment,
            device.bus,
            device.device,
            device.function,
            unit,
        )
    }
    const READ_WRITE: DmaPermissions = DmaPermissions {
        device_read: true,
        device_write: true,
    };

    fn domain<const N: usize>() -> DmaDomain<N> {
        DmaDomain::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 7), 48).unwrap()
    }

    #[test]
    fn mapping_is_not_usable_until_publication_invalidation_completes() {
        let mut domain = domain::<2>();
        let (lease, publish) = domain.map(0x1000, 0x20_000, 0x2000, READ_WRITE).unwrap();
        assert_eq!(publish.kind(), InvalidationKind::PublishMapping);
        assert_eq!(publish.device(), DEVICE_A);
        assert_eq!(publish.domain_id(), 7);
        assert_eq!(publish.range(), (0x1000, 0x2000));
        assert_eq!(publish.physical_base(), 0x20_000);
        assert_eq!(publish.permissions(), READ_WRITE);
        assert!(!domain.permits_access(DEVICE_A, 0x1000, 0x1000, DmaAccess::DeviceRead));

        domain.record_invalidation_complete(flushed(publish)).unwrap();
        assert!(domain.permits_access(DEVICE_A, 0x1000, 0x2000, DmaAccess::DeviceRead));
        assert!(domain.permits_access(DEVICE_A, 0x2000, 0x1000, DmaAccess::DeviceWrite));
        assert!(!domain.permits_access(DEVICE_A, 0x0fff, 0x1000, DmaAccess::DeviceRead));
        assert!(!domain.permits_access(DEVICE_A, 0x2fff, 2, DmaAccess::DeviceRead));
        assert_eq!(
            domain.record_invalidation_complete(flushed(publish)),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert_eq!(
            domain.unmap(lease).unwrap().kind(),
            InvalidationKind::RevokeMapping
        );
    }

    #[test]
    fn unmap_revokes_access_before_waiting_for_invalidation() {
        let mut domain = domain::<1>();
        let (lease, publish) = domain.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        let revoke = domain.unmap(lease).unwrap();
        assert!(!domain.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            domain.map(0x6000, 0x50_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingTableFull),
        );
        domain.record_invalidation_complete(flushed(revoke)).unwrap();
        assert_eq!(
            domain.record_invalidation_complete(flushed(revoke)),
            Err(DmaError::InvalidationOutOfOrder),
        );

        let (replacement, next_publish) =
            domain.map(0x4000, 0x50_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(
            domain.record_invalidation_complete(flushed(revoke)),
            Err(DmaError::InvalidationOutOfOrder),
        );
        domain.record_invalidation_complete(flushed(next_publish)).unwrap();
        assert_eq!(domain.unmap(lease), Err(DmaError::StaleMapping));
        assert!(domain.unmap(replacement).is_ok());
    }

    #[test]
    fn cancelling_pending_publication_reserves_the_range_until_revocation_completes() {
        let mut domain = domain::<1>();
        let (lease, publish) = domain.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        let revoke = domain.unmap(lease).unwrap();
        assert_eq!(revoke.kind(), InvalidationKind::RevokeMapping);
        assert_eq!(revoke.range(), publish.range());
        assert_eq!(revoke.physical_base(), publish.physical_base());
        assert_eq!(domain.unmap(lease), Err(DmaError::StaleMapping));
        assert_eq!(
            domain.record_invalidation_complete(flushed(publish)),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert!(!domain.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            domain.map(0x6000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingConflict),
        );
        domain.record_invalidation_complete(flushed(revoke)).unwrap();
        assert!(domain.map(0x6000, 0x40_000, PAGE_SIZE, READ_WRITE).is_ok());
    }

    #[test]
    fn a_quarantined_device_can_revoke_a_mapping_awaiting_publication() {
        let mut domain = domain::<1>();
        let (lease, publish) = domain.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain
            .record_fault(
                DEVICE_A,
                DmaFaultObservation {
                    iova: 0x4000,
                    access: DmaAccess::DeviceRead,
                    reason: DmaFaultReason::TranslationMiss,
                },
            )
            .unwrap();
        assert_eq!(
            domain.record_invalidation_complete(flushed(publish)),
            Err(DmaError::DeviceQuarantined),
        );
        let revoke = domain.unmap(lease).unwrap();
        domain.record_invalidation_complete(flushed(revoke)).unwrap();
        assert_eq!(
            domain.map(0x6000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::DeviceQuarantined),
        );
    }

    #[test]
    fn a_failed_publication_quarantines_the_domain_and_keeps_both_ranges_reserved() {
        let mut domain = domain::<2>();
        let (_, active) = domain.map(0x1000, 0x20_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_complete(flushed(active)).unwrap();
        let (lease, publish) = domain.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_failed(publish).unwrap();
        assert!(!domain.permits_access(DEVICE_A, 0x1000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert!(!domain.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceWrite));
        assert_eq!(domain.record_invalidation_complete(flushed(publish)), Err(DmaError::InvalidationOutOfOrder));
        assert_eq!(domain.map(0x7000, 0x50_000, PAGE_SIZE, READ_WRITE), Err(DmaError::DeviceQuarantined));

        let revoke = domain.unmap(lease).unwrap();
        assert_eq!(revoke.range(), publish.range());
        assert_eq!(revoke.physical_base(), publish.physical_base());
        domain.record_invalidation_complete(flushed(revoke)).unwrap();
        assert_eq!(domain.unmap(lease), Err(DmaError::StaleMapping));
        assert!(!domain.permits_access(DEVICE_A, 0x1000, PAGE_SIZE, DmaAccess::DeviceRead));
    }

    #[test]
    fn failed_revocation_requires_a_fresh_completion_after_retry() {
        use std::sync::{Barrier, Mutex};

        let mut domain = domain::<1>();
        let (lease, publish) = domain.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        let first = domain.unmap(lease).unwrap();
        domain.record_invalidation_failed(first).unwrap();
        let domain = Mutex::new(domain);
        let retry_started = Barrier::new(2);

        std::thread::scope(|threads| {
            let backend = threads.spawn(|| {
                let retry = domain.lock().unwrap().unmap(lease).unwrap();
                retry_started.wait();
                retry
            });
            retry_started.wait();
            let mut domain = domain.lock().unwrap();
            assert_eq!(domain.record_invalidation_complete(flushed(first)), Err(DmaError::InvalidationOutOfOrder));
            assert_eq!(domain.record_invalidation_failed(first), Err(DmaError::InvalidationOutOfOrder));
            assert_eq!(domain.unmap(lease), Err(DmaError::StaleMapping));
            assert_eq!(domain.mappings.iter().flatten().count(), 1);
            domain.record_invalidation_complete(flushed(backend.join().unwrap())).unwrap();
            assert_eq!(domain.mappings.iter().flatten().count(), 0);
            assert_eq!(domain.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE), Err(DmaError::DeviceQuarantined));
        });
    }

    #[test]
    fn a_failure_report_from_another_domain_cannot_quarantine_this_domain() {
        let mut original = domain::<1>();
        let (_, old) = original.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        let mut current = domain::<1>();
        let (_, own) = current.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(current.record_invalidation_failed(old), Err(DmaError::InvalidationOutOfOrder));
        current.record_invalidation_complete(flushed(own)).unwrap();
        assert!(current.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
    }

    #[test]
    fn only_current_revocation_releases_the_exact_owned_range() {
        let mut domain = domain::<1>();
        let (lease, publish) = domain.map(0x4000, 0x80_000, 2 * PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(
            domain.record_invalidation_complete(flushed(publish)),
            Ok(InvalidationCompletion::Published),
        );
        let initial = domain.unmap(lease).unwrap();
        domain.record_invalidation_failed(initial).unwrap();
        let retry = domain.unmap(lease).unwrap();
        assert_eq!(
            domain.record_invalidation_complete(flushed(initial)),
            Err(DmaError::InvalidationOutOfOrder),
        );
        let InvalidationCompletion::Revoked(range) = domain.record_invalidation_complete(flushed(retry)).unwrap()
        else {
            panic!("revocation did not return the released range");
        };
        assert_eq!(range.into_physical_range(), (0x80_000, 2 * PAGE_SIZE));
        assert_eq!(
            domain.record_invalidation_complete(flushed(retry)),
            Err(DmaError::InvalidationOutOfOrder),
        );
    }

    #[test]
    fn a_mapping_lease_is_specific_to_its_domain() {
        let mut original = domain::<1>();
        let (lease, _) = original
            .map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE)
            .unwrap();
        let mut independent = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 8), 48).unwrap();
        let (own_lease, _) = independent
            .map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE)
            .unwrap();
        assert_eq!(independent.unmap(lease), Err(DmaError::StaleMapping));
        assert!(independent.unmap(own_lease).is_ok());
    }

    #[test]
    fn recreated_domain_only_accepts_its_own_leases_and_completions() {
        let (old_lease, old_publish, old_revoke) = {
            let mut old = domain::<1>();
            let (lease, publish) = old.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
            old.record_invalidation_complete(flushed(publish)).unwrap();
            let revoke = old.unmap(lease).unwrap();
            old.record_invalidation_complete(flushed(revoke)).unwrap();
            (lease, publish, revoke)
        };

        let mut current = domain::<1>();
        let (lease, publish) = current.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(
            current.record_invalidation_complete(flushed(old_publish)),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert!(!current.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
        current.record_invalidation_complete(flushed(publish)).unwrap();
        assert_eq!(current.unmap(old_lease), Err(DmaError::StaleMapping));
        let revoke = current.unmap(lease).unwrap();
        assert_eq!(
            current.record_invalidation_complete(flushed(old_revoke)),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert_eq!(
            current.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingConflict),
        );
        current.record_invalidation_complete(flushed(revoke)).unwrap();
        assert!(current.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).is_ok());
    }

    #[test]
    fn mapping_rejects_bad_ranges_aliases_and_unbounded_permissions() {
        let mut domain = domain::<2>();
        assert_eq!(
            domain.map(0x1001, 0x20_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::InvalidRange),
        );
        assert_eq!(
            domain.map(0x1000, 0x20_000, 0, READ_WRITE),
            Err(DmaError::InvalidRange),
        );
        assert_eq!(
            domain.map(0x1000, 0, PAGE_SIZE, READ_WRITE),
            Err(DmaError::InvalidRange),
        );
        assert_eq!(
            domain.map(
                0x1000,
                0x20_000,
                PAGE_SIZE,
                DmaPermissions {
                    device_read: false,
                    device_write: false,
                },
            ),
            Err(DmaError::InvalidPermissions),
        );
        domain.map(0x1000, 0x20_000, 0x2000, READ_WRITE).unwrap();
        assert_eq!(
            domain.map(0x2000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingConflict),
        );
        assert_eq!(
            domain.map(0x4000, 0x21_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingConflict),
        );
        assert_eq!(
            domain.map(1_u64 << 48, 0x60_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::InvalidRange),
        );
    }

    #[test]
    fn device_read_and_write_permissions_are_independent() {
        let mut domain = domain::<1>();
        let read_only = DmaPermissions {
            device_read: true,
            device_write: false,
        };
        let (_, publish) = domain.map(0xa000, 0xa0_000, PAGE_SIZE, read_only).unwrap();
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        assert!(domain.permits_access(DEVICE_A, 0xa000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert!(!domain.permits_access(DEVICE_A, 0xa000, PAGE_SIZE, DmaAccess::DeviceWrite));
    }

    #[test]
    fn mappings_cannot_be_used_by_another_pci_function() {
        let mut domain = domain::<1>();
        let (_, publish) = domain.map(0x8000, 0x80_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        assert!(!domain.permits_access(DEVICE_B, 0x8000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            DmaDomain::<1>::new(&at(PciDevice {
                    device: 32,
                    ..DEVICE_A
                }, UNIT), DomainIdLease::host_test_fixture(UNIT, 7), 48)
            .err(),
            Some(DmaError::InvalidDevice),
        );
        assert_eq!(
            DmaDomain::<1>::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 0), 48).err(),
            Some(DmaError::InvalidDomain),
        );
        assert_eq!(
            DmaDomain::<1>::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 7), 65).err(),
            Some(DmaError::UnsupportedAddressWidth),
        );
        for unit in [0, UNIT + 0x800] {
            assert_eq!(
                DmaDomain::<1>::new(&at(DEVICE_A, unit), DomainIdLease::host_test_fixture(unit, 7), 48).err(),
                Some(DmaError::InvalidUnit),
            );
        }
        // A lease from a unit other than the one the firmware resolved
        // for this endpoint is refused, in either direction.
        for (resolved, leased) in [(UNIT, UNIT + 0x1000), (UNIT + 0x1000, UNIT)] {
            assert_eq!(
                DmaDomain::<1>::new(&at(DEVICE_A, resolved), DomainIdLease::host_test_fixture(leased, 7), 48)
                    .err(),
                Some(DmaError::InvalidUnit),
            );
        }
    }

    #[test]
    fn a_domain_id_returns_only_after_every_mapping_was_revoked_with_evidence() {
        let mut ids = DomainIdAllocator::<2>::new(UNIT, 5).unwrap();
        let first = ids.allocate().unwrap();
        let second = ids.allocate().unwrap();
        assert_eq!((first.domain_id(), second.domain_id(), first.unit_base()), (5, 6, UNIT));
        assert_eq!(ids.allocate().err(), Some(DmaError::DomainIdsExhausted));

        let mut domain = DmaDomain::<2>::new(&at(DEVICE_A, UNIT), first, 48).unwrap();
        let (lease, publish) = domain.map(0x1000, 0x20_000, PAGE_SIZE, READ_WRITE).unwrap();
        // Pending publication is outstanding.
        let (mut domain, refusal) = domain.retire().unwrap_err();
        assert_eq!(refusal, DmaError::MappingsOutstanding);
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        // Active mapping is outstanding.
        let (mut domain, _) = domain.retire().unwrap_err();
        let revoke = domain.unmap(lease).unwrap();
        // Revoked in policy but not yet flushed: still outstanding.
        let (mut domain, _) = domain.retire().unwrap_err();
        domain.record_invalidation_complete(flushed(revoke)).unwrap();
        let retired = domain.retire().unwrap();
        assert_eq!(retired.domain_id(), 5);
        assert_eq!(ids.leased(), 2);
        let evidence = detached(&retired);
        let target = retired.detach_target();
        let receipt = ids.release(retired, evidence).unwrap();
        // The receipt names exactly the retirement that went back.
        assert_eq!(receipt.target(), target);
        assert_eq!(ids.leased(), 1);
        // The id comes back, and only then.
        assert_eq!(ids.allocate().unwrap().domain_id(), 5);
        drop(second);
    }

    #[test]
    fn a_failed_revocation_keeps_the_domain_id_out_of_reuse() {
        let mut ids = DomainIdAllocator::<1>::new(UNIT, 9).unwrap();
        let mut domain = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), ids.allocate().unwrap(), 48).unwrap();
        let (lease, publish) = domain.map(0x1000, 0x20_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        let revoke = domain.unmap(lease).unwrap();
        domain.record_invalidation_failed(revoke).unwrap();
        let (domain, refusal) = domain.retire().unwrap_err();
        assert_eq!(refusal, DmaError::MappingsOutstanding);
        // Dropping the domain without retiring leaks the id on purpose.
        drop(domain);
        assert_eq!(ids.allocate().err(), Some(DmaError::DomainIdsExhausted));
    }

    #[test]
    fn retired_ids_go_back_only_to_the_allocator_and_unit_that_leased_them() {
        let mut ids = DomainIdAllocator::<1>::new(UNIT, 3).unwrap();
        let mut twin = DomainIdAllocator::<1>::new(UNIT, 3).unwrap();
        let mut other_unit = DomainIdAllocator::<1>::new(UNIT + 0x1000, 3).unwrap();
        let domain = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), ids.allocate().unwrap(), 48).unwrap();
        let _ = twin.allocate().unwrap();
        let retired = domain.retire().unwrap();
        // Same id and unit, but another allocator instance; then the
        // same id from an allocator on another unit.
        let evidence = detached(&retired);
        assert_eq!(twin.release(retired, evidence), Err(DmaError::ForeignDomainId));
        let elsewhere = DmaDomain::<1>::new(&at(DEVICE_A, UNIT + 0x1000), other_unit.allocate().unwrap(), 48).unwrap();
        let retired = elsewhere.retire().unwrap();
        let evidence = detached(&retired);
        assert_eq!(ids.release(retired, evidence), Err(DmaError::ForeignDomainId));
        // An id this allocator never leased is refused too.
        let unleased = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), DomainIdLease::host_test_fixture(UNIT, 3), 48)
            .unwrap();
        let retired = unleased.retire().unwrap();
        let evidence = detached(&retired);
        assert_eq!(ids.release(retired, evidence), Err(DmaError::ForeignDomainId));
        assert_eq!((ids.leased(), twin.leased(), other_unit.leased()), (1, 1, 1));

        for (unit, first) in [(0, 1), (UNIT + 0x800, 1), (UNIT, 0), (UNIT, u16::MAX)] {
            assert!(DomainIdAllocator::<2>::new(unit, first).is_err());
        }
        assert!(DomainIdAllocator::<1>::new(UNIT, u16::MAX).is_ok());
    }

    #[test]
    fn a_retired_id_returns_only_with_detach_evidence_minted_for_that_very_retirement() {
        use crate::iommu_backend::AmdViDomainDetached;
        let mut ids = DomainIdAllocator::<2>::new(UNIT, 5).unwrap();
        let first = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), ids.allocate().unwrap(), 48).unwrap();
        let second = DmaDomain::<1>::new(&at(DEVICE_B, UNIT), ids.allocate().unwrap(), 48).unwrap();
        let (first, second) = (first.retire().unwrap(), second.retire().unwrap());
        let target = first.detach_target();
        assert_eq!(
            (target.unit_base(), target.family(), target.device(), target.domain_id()),
            (UNIT, IommuFamily::IntelVtd, DEVICE_A, 5)
        );
        // The other retirement's evidence, the other family's evidence,
        // and evidence minted on another unit are all refused, and each
        // refusal keeps the id leased.
        let swapped = detached(&second);
        assert_eq!(ids.release(first, swapped), Err(DmaError::DomainNotDetached));
        let amd = AmdViDomainDetached::host_test_fixture(second.detach_target(), UNIT);
        assert_eq!(ids.release(second, amd), Err(DmaError::DomainNotDetached));
        assert_eq!(ids.leased(), 2);

        let mut ids = DomainIdAllocator::<1>::new(UNIT, 5).unwrap();
        let retired = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), ids.allocate().unwrap(), 48)
            .unwrap()
            .retire()
            .unwrap();
        let elsewhere = VtdDomainDetached::host_test_fixture(retired.detach_target(), UNIT + 0x1000);
        assert_eq!(ids.release(retired, elsewhere), Err(DmaError::DomainNotDetached));
        assert_eq!(ids.leased(), 1);

        // Evidence for an earlier retirement of the same id, device and
        // unit does not release a later one.
        let mut ids = DomainIdAllocator::<1>::new(UNIT, 5).unwrap();
        let earlier = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), ids.allocate().unwrap(), 48)
            .unwrap()
            .retire()
            .unwrap();
        let (used, kept) = (detached(&earlier), detached(&earlier));
        let _receipt = ids.release(earlier, used).unwrap();
        let later = DmaDomain::<1>::new(&at(DEVICE_A, UNIT), ids.allocate().unwrap(), 48)
            .unwrap()
            .retire()
            .unwrap();
        assert_eq!(later.domain_id(), 5);
        assert_eq!(ids.release(later, kept), Err(DmaError::DomainNotDetached));
        assert_eq!(ids.allocate().err(), Some(DmaError::DomainIdsExhausted));
    }

    #[test]
    fn only_a_flush_on_the_devices_own_unit_completes_its_request() {
        let mut domain = domain::<1>();
        let (_, publish) = domain.map(0x8000, 0x80_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(publish.unit_base(), UNIT);
        // Evidence from another unit (even for this exact request) is
        // refused and the mapping stays pending, not active or failed.
        assert_eq!(
            domain.record_invalidation_complete(VtdDomainIotlbFlushed::host_test_fixture(
                publish,
                UNIT + 0x1000,
            )),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert!(!domain.permits_access(DEVICE_A, 0x8000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert!(!domain.is_quarantined());
        assert_eq!(
            domain.record_invalidation_complete(flushed(publish)),
            Ok(InvalidationCompletion::Published),
        );
        // A domain bound to another unit issues requests naming that unit.
        let mut elsewhere = DmaDomain::<1>::new(&at(DEVICE_A, UNIT + 0x1000), DomainIdLease::host_test_fixture(UNIT + 0x1000, 7), 48).unwrap();
        let (_, other) = elsewhere.map(0x8000, 0x80_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(other.unit_base(), UNIT + 0x1000);
    }

    #[test]
    fn fault_quarantine_is_device_bound_permanent_and_fails_closed() {
        let mut domain = domain::<1>();
        let (lease, publish) = domain
            .map(0x9000, 0x90_000, PAGE_SIZE, READ_WRITE)
            .unwrap();
        domain.record_invalidation_complete(flushed(publish)).unwrap();
        let fault = DmaFaultObservation {
            iova: 0x9000,
            access: DmaAccess::DeviceWrite,
            reason: DmaFaultReason::WritePermission,
        };
        assert_eq!(
            domain.record_fault(DEVICE_B, fault),
            Err(DmaError::InvalidDevice),
        );
        domain.record_fault(DEVICE_A, fault).unwrap();
        assert_eq!(domain.quarantine_fault(), Some(fault));
        assert!(!domain.permits_access(DEVICE_A, 0x9000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            domain.map(0xb000, 0xb0_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::DeviceQuarantined),
        );
        assert_eq!(
            domain.unmap(lease).unwrap().kind(),
            InvalidationKind::RevokeMapping,
        );
        domain
            .record_fault(
                DEVICE_A,
                DmaFaultObservation {
                    iova: 0xb000,
                    access: DmaAccess::DeviceRead,
                    reason: DmaFaultReason::TranslationMiss,
                },
            )
            .unwrap();
        assert_eq!(domain.quarantine_fault(), Some(fault));
    }

    #[test]
    fn quarantine_preserves_each_known_and_unknown_fault_cause() {
        for reason in [
            DmaFaultReason::TranslationMiss,
            DmaFaultReason::ReadPermission,
            DmaFaultReason::WritePermission,
            DmaFaultReason::MalformedRequest,
            DmaFaultReason::Unknown,
        ] {
            let mut domain = domain::<1>();
            let fault = DmaFaultObservation {
                iova: 0x1000,
                access: DmaAccess::DeviceRead,
                reason,
            };
            domain.record_fault(DEVICE_A, fault).unwrap();
            assert_eq!(domain.quarantine_fault(), Some(fault));
        }
    }
}
