//! Device-bound DMA mapping state and invalidation completion contract.
//!
//! This is software policy only. It does not allocate page tables, issue
//! VT-d/AMD-Vi commands, or prove that a caller actually completed a flush.

use core::sync::atomic::{AtomicU64, Ordering};

const PAGE_SIZE: u64 = 4096;
static NEXT_DOMAIN_INSTANCE: AtomicU64 = AtomicU64::new(1);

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DmaFaultReason {
    TranslationMiss,
    ReadPermission,
    WritePermission,
    MalformedRequest,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaFaultObservation {
    pub iova: u64,
    pub access: DmaAccess,
    pub reason: DmaFaultReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MappingState {
    PendingMap,
    Active,
    PendingUnmap,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Mapping {
    state: MappingState,
    generation: u64,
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

/// Opaque request for a backend to publish or revoke one device/domain range.
/// Its fields cannot be forged outside this module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidationRequest {
    kind: InvalidationKind,
    device: PciDevice,
    domain_id: u16,
    domain_instance: u64,
    iova_base: u64,
    physical_base: u64,
    length: u64,
    permissions: DmaPermissions,
    slot: usize,
    generation: u64,
}

impl InvalidationRequest {
    pub const fn kind(self) -> InvalidationKind {
        self.kind
    }

    pub const fn device(self) -> PciDevice {
        self.device
    }

    pub const fn domain_id(self) -> u16 {
        self.domain_id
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
pub struct DmaMappingLease {
    device: PciDevice,
    domain_id: u16,
    domain_instance: u64,
    slot: usize,
    generation: u64,
}

/// A bounded mapping ledger for one PCI function and one IOMMU domain.
///
/// The caller must serialize access. Physical frames must already be owned
/// and pinned by the caller. A mapping is unusable until its publication
/// invalidation is recorded complete, and an unmap retains the slot until its
/// revocation invalidation is recorded complete. Leases and requests belong
/// to one ledger lifetime, even when the same hardware domain ID is reused.
pub struct DmaDomain<const N: usize> {
    device: PciDevice,
    domain_id: u16,
    instance: u64,
    address_width: u8,
    mappings: [Option<Mapping>; N],
    next_generation: u64,
    quarantine_fault: Option<DmaFaultObservation>,
}

impl<const N: usize> DmaDomain<N> {
    pub fn new(device: PciDevice, domain_id: u16, address_width: u8) -> Result<Self, DmaError> {
        if !device.is_valid() {
            return Err(DmaError::InvalidDevice);
        }
        if domain_id == 0 {
            return Err(DmaError::InvalidDomain);
        }
        if !(32..=64).contains(&address_width) {
            return Err(DmaError::UnsupportedAddressWidth);
        }
        // Instances only identify objects. They do not publish mappings or
        // replace the caller's serialization and hardware invalidation.
        let instance = NEXT_DOMAIN_INSTANCE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| DmaError::GenerationExhausted)?;
        Ok(Self {
            device,
            domain_id,
            instance,
            address_width,
            mappings: [None; N],
            next_generation: 1,
            quarantine_fault: None,
        })
    }

    /// Record a fault report for this exact device and permanently refuse
    /// further policy mappings. This is not a hardware isolation action:
    /// callers must still quiesce/reset the device and prove invalidation.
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

    pub const fn quarantine_fault(&self) -> Option<DmaFaultObservation> {
        self.quarantine_fault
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
            device: self.device,
            domain_id: self.domain_id,
            domain_instance: self.instance,
            iova_base: mapping.iova_base,
            physical_base: mapping.physical_base,
            length: mapping.length,
            permissions: mapping.permissions,
            slot,
            generation: mapping.generation,
        }
    }

    pub fn map(
        &mut self,
        iova_base: u64,
        physical_base: u64,
        length: u64,
        permissions: DmaPermissions,
    ) -> Result<(DmaMappingLease, InvalidationRequest), DmaError> {
        if self.quarantine_fault.is_some() {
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

    /// Revoke an active mapping or cancel an incomplete publication. The
    /// serialized backend must retire any outstanding publication, clear the
    /// translation and verify revocation before the range or frames can be reused.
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
            mapping.state = MappingState::PendingUnmap;
            *mapping
        };
        Ok(self.invalidation(lease.slot, mapping, InvalidationKind::RevokeMapping))
    }

    /// Record a backend's completion report after publishing or revoking the
    /// translation and completing all required architecture-specific flushes.
    /// This API cannot independently prove hardware completion.
    pub fn record_invalidation_complete(
        &mut self,
        request: InvalidationRequest,
    ) -> Result<(), DmaError> {
        if request.device != self.device
            || request.domain_id != self.domain_id
            || request.domain_instance != self.instance
        {
            return Err(DmaError::InvalidationOutOfOrder);
        }
        let Some(entry) = self.mappings.get_mut(request.slot) else {
            return Err(DmaError::InvalidationOutOfOrder);
        };
        let Some(mapping) = entry.as_mut() else {
            return Err(DmaError::InvalidationOutOfOrder);
        };
        if mapping.generation != request.generation
            || mapping.iova_base != request.iova_base
            || mapping.physical_base != request.physical_base
            || mapping.length != request.length
            || mapping.permissions != request.permissions
        {
            return Err(DmaError::InvalidationOutOfOrder);
        }
        match (request.kind, mapping.state) {
            (InvalidationKind::PublishMapping, MappingState::PendingMap) => {
                if self.quarantine_fault.is_some() {
                    return Err(DmaError::DeviceQuarantined);
                }
                mapping.state = MappingState::Active;
            }
            (InvalidationKind::RevokeMapping, MappingState::PendingUnmap) => {
                *entry = None;
            }
            _ => return Err(DmaError::InvalidationOutOfOrder),
        }
        Ok(())
    }

    pub fn permits_access(
        &self,
        device: PciDevice,
        iova: u64,
        length: u64,
        access: DmaAccess,
    ) -> bool {
        if device != self.device || length == 0 || self.quarantine_fault.is_some() {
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
    const READ_WRITE: DmaPermissions = DmaPermissions {
        device_read: true,
        device_write: true,
    };

    fn domain<const N: usize>() -> DmaDomain<N> {
        DmaDomain::new(DEVICE_A, 7, 48).unwrap()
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

        domain.record_invalidation_complete(publish).unwrap();
        assert!(domain.permits_access(DEVICE_A, 0x1000, 0x2000, DmaAccess::DeviceRead));
        assert!(domain.permits_access(DEVICE_A, 0x2000, 0x1000, DmaAccess::DeviceWrite));
        assert!(!domain.permits_access(DEVICE_A, 0x0fff, 0x1000, DmaAccess::DeviceRead));
        assert!(!domain.permits_access(DEVICE_A, 0x2fff, 2, DmaAccess::DeviceRead));
        assert_eq!(
            domain.record_invalidation_complete(publish),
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
        domain.record_invalidation_complete(publish).unwrap();
        let revoke = domain.unmap(lease).unwrap();
        assert!(!domain.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            domain.map(0x6000, 0x50_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingTableFull),
        );
        domain.record_invalidation_complete(revoke).unwrap();
        assert_eq!(
            domain.record_invalidation_complete(revoke),
            Err(DmaError::InvalidationOutOfOrder),
        );

        let (replacement, next_publish) =
            domain.map(0x4000, 0x50_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(
            domain.record_invalidation_complete(revoke),
            Err(DmaError::InvalidationOutOfOrder),
        );
        domain.record_invalidation_complete(next_publish).unwrap();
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
            domain.record_invalidation_complete(publish),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert!(!domain.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            domain.map(0x6000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingConflict),
        );
        domain.record_invalidation_complete(revoke).unwrap();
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
            domain.record_invalidation_complete(publish),
            Err(DmaError::DeviceQuarantined),
        );
        let revoke = domain.unmap(lease).unwrap();
        domain.record_invalidation_complete(revoke).unwrap();
        assert_eq!(
            domain.map(0x6000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::DeviceQuarantined),
        );
    }

    #[test]
    fn a_mapping_lease_is_specific_to_its_domain() {
        let mut original = domain::<1>();
        let (lease, _) = original
            .map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE)
            .unwrap();
        let mut independent = DmaDomain::<1>::new(DEVICE_A, 8, 48).unwrap();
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
            old.record_invalidation_complete(publish).unwrap();
            let revoke = old.unmap(lease).unwrap();
            old.record_invalidation_complete(revoke).unwrap();
            (lease, publish, revoke)
        };

        let mut current = domain::<1>();
        let (lease, publish) = current.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE).unwrap();
        assert_eq!(
            current.record_invalidation_complete(old_publish),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert!(!current.permits_access(DEVICE_A, 0x4000, PAGE_SIZE, DmaAccess::DeviceRead));
        current.record_invalidation_complete(publish).unwrap();
        assert_eq!(current.unmap(old_lease), Err(DmaError::StaleMapping));
        let revoke = current.unmap(lease).unwrap();
        assert_eq!(
            current.record_invalidation_complete(old_revoke),
            Err(DmaError::InvalidationOutOfOrder),
        );
        assert_eq!(
            current.map(0x4000, 0x40_000, PAGE_SIZE, READ_WRITE),
            Err(DmaError::MappingConflict),
        );
        current.record_invalidation_complete(revoke).unwrap();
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
        domain.record_invalidation_complete(publish).unwrap();
        assert!(domain.permits_access(DEVICE_A, 0xa000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert!(!domain.permits_access(DEVICE_A, 0xa000, PAGE_SIZE, DmaAccess::DeviceWrite));
    }

    #[test]
    fn mappings_cannot_be_used_by_another_pci_function() {
        let mut domain = domain::<1>();
        let (_, publish) = domain.map(0x8000, 0x80_000, PAGE_SIZE, READ_WRITE).unwrap();
        domain.record_invalidation_complete(publish).unwrap();
        assert!(!domain.permits_access(DEVICE_B, 0x8000, PAGE_SIZE, DmaAccess::DeviceRead));
        assert_eq!(
            DmaDomain::<1>::new(
                PciDevice {
                    device: 32,
                    ..DEVICE_A
                },
                7,
                48,
            )
            .err(),
            Some(DmaError::InvalidDevice),
        );
        assert_eq!(
            DmaDomain::<1>::new(DEVICE_A, 0, 48).err(),
            Some(DmaError::InvalidDomain),
        );
        assert_eq!(
            DmaDomain::<1>::new(DEVICE_A, 7, 65).err(),
            Some(DmaError::UnsupportedAddressWidth),
        );
    }

    #[test]
    fn fault_quarantine_is_device_bound_permanent_and_fails_closed() {
        let mut domain = domain::<1>();
        let (lease, publish) = domain
            .map(0x9000, 0x90_000, PAGE_SIZE, READ_WRITE)
            .unwrap();
        domain.record_invalidation_complete(publish).unwrap();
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
