//! Fail-closed driver trust and hardware ownership policy.
//!
//! This module is policy-only: it does not load images, verify signatures,
//! program an IOMMU, enable PCI bus mastering, or initialize native drivers.
//! Digest evidence must come from an audited SHA-256 implementation. No
//! provider is currently wired into the boot path, so native binding stays
//! disabled regardless of device discovery.

pub const SHA256_BYTES: usize = 32;
pub const MAX_INIT_STEPS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PciIdentity {
    pub vendor_id: u16,
    pub device_id: u16,
    pub subsystem_vendor_id: u16,
    pub subsystem_device_id: u16,
    pub revision: u8,
    pub class: u8,
    pub subclass: u8,
    pub programming_interface: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DriverManifest {
    pub driver_id: u32,
    pub abi_version: u16,
    pub hardware: PciIdentity,
    pub image_sha256: [u8; SHA256_BYTES],
    pub manifest_sha256: [u8; SHA256_BYTES],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrustedDriver {
    pub manifest: DriverManifest,
    pub pinned_manifest_sha256: [u8; SHA256_BYTES],
}

pub const TRUSTED_DRIVERS: [TrustedDriver; 0] = [];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DriverError {
    NotTrusted,
    InvalidManifest,
    ManifestIntegrityMismatch,
    ImageIntegrityMismatch,
    SignatureUnverified,
    IsolationUnavailable,
    ResourceConflict,
    ResourceTableFull,
    InvalidResource,
    StaleLease,
    InvalidInitialization,
    RollbackCapacityExceeded,
}

/// Registry lookup is exact across the complete PCI identity tuple. There is
/// deliberately no vendor-only, class-only, or wildcard fallback.
pub fn find_trusted_driver<'a>(
    registry: &'a [TrustedDriver],
    hardware: PciIdentity,
) -> Result<&'a TrustedDriver, DriverError> {
    registry
        .iter()
        .find(|entry| entry.manifest.hardware == hardware)
        .ok_or(DriverError::NotTrusted)
}

pub fn trusted_registry() -> &'static [TrustedDriver] {
    &TRUSTED_DRIVERS
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegrityEvidence {
    /// SHA-256 values computed over canonical manifest bytes and the complete
    /// driver image by a trusted verifier.
    manifest_sha256: [u8; SHA256_BYTES],
    image_sha256: [u8; SHA256_BYTES],
}

pub fn verify_manifest_integrity(
    trusted: &TrustedDriver,
    presented: &DriverManifest,
    evidence: IntegrityEvidence,
) -> Result<(), DriverError> {
    if trusted.manifest.driver_id == 0
        || trusted.manifest.abi_version == 0
        || trusted.manifest.hardware.vendor_id == 0
        || trusted.manifest.hardware.vendor_id == u16::MAX
        || trusted.manifest.image_sha256.iter().all(|byte| *byte == 0)
        || trusted.manifest.manifest_sha256.iter().all(|byte| *byte == 0)
    {
        return Err(DriverError::InvalidManifest);
    }
    if presented != &trusted.manifest {
        return Err(DriverError::InvalidManifest);
    }
    if trusted.pinned_manifest_sha256 != trusted.manifest.manifest_sha256
        || evidence.manifest_sha256 != trusted.pinned_manifest_sha256
    {
        return Err(DriverError::ManifestIntegrityMismatch);
    }
    if evidence.image_sha256 != trusted.manifest.image_sha256 {
        return Err(DriverError::ImageIntegrityMismatch);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaIsolationEvidence {
    remapping_table_valid: bool,
    iommu_unit_enabled: bool,
    interrupt_remapping_enabled: bool,
    device_group_isolated: bool,
    device_domain_attached: bool,
    mappings_validated: bool,
}

impl DmaIsolationEvidence {
    pub const fn denies_all() -> Self {
        Self {
            remapping_table_valid: false,
            iommu_unit_enabled: false,
            interrupt_remapping_enabled: false,
            device_group_isolated: false,
            device_domain_attached: false,
            mappings_validated: false,
        }
    }

    pub const fn permits_dma(self) -> bool {
        self.remapping_table_valid
            && self.iommu_unit_enabled
            && self.interrupt_remapping_enabled
            && self.device_group_isolated
            && self.device_domain_attached
            && self.mappings_validated
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuthorizationEvidence {
    exact_registry_match: bool,
    manifest_integrity_verified: bool,
    manifest_signature_verified: bool,
    exclusive_resources_owned: bool,
    dma: DmaIsolationEvidence,
}

pub fn authorize_native_driver(evidence: AuthorizationEvidence) -> Result<(), DriverError> {
    if !evidence.exact_registry_match {
        return Err(DriverError::NotTrusted);
    }
    if !evidence.manifest_integrity_verified {
        return Err(DriverError::ManifestIntegrityMismatch);
    }
    if !evidence.manifest_signature_verified {
        return Err(DriverError::SignatureUnverified);
    }
    if !evidence.exclusive_resources_owned {
        return Err(DriverError::ResourceConflict);
    }
    if !evidence.dma.permits_dma() {
        return Err(DriverError::IsolationUnavailable);
    }
    Ok(())
}

/// This remains false until the boot path has a signature verifier, an
/// operational IOMMU backend, and a native-driver lifecycle implementation.
pub const fn native_binding_available() -> bool {
    false
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PciLocation {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HardwareResource {
    Memory { base: u64, length: u64 },
    IoPort { base: u16, length: u16 },
    Interrupt { vector: u8 },
    DmaDomain { segment: u16, domain: u16 },
}

impl HardwareResource {
    fn validate(self) -> Result<(), DriverError> {
        match self {
            Self::Memory { base, length } => {
                if base == 0 || length == 0 || base.checked_add(length).is_none() {
                    return Err(DriverError::InvalidResource);
                }
            }
            Self::IoPort { base, length } => {
                if base == 0
                    || length == 0
                    || u32::from(base) + u32::from(length) > 0x1_0000
                {
                    return Err(DriverError::InvalidResource);
                }
            }
            Self::Interrupt { vector } if !(0x20..=0xfe).contains(&vector) => {
                return Err(DriverError::InvalidResource);
            }
            Self::Interrupt { .. } | Self::DmaDomain { .. } => {}
        }
        Ok(())
    }

    fn conflicts(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::Memory { base: a, length: al },
                Self::Memory { base: b, length: bl },
            ) => a < b.saturating_add(bl) && b < a.saturating_add(al),
            (
                Self::IoPort { base: a, length: al },
                Self::IoPort { base: b, length: bl },
            ) => {
                u32::from(a) < u32::from(b) + u32::from(bl)
                    && u32::from(b) < u32::from(a) + u32::from(al)
            }
            (Self::Interrupt { vector: a }, Self::Interrupt { vector: b }) => a == b,
            (
                Self::DmaDomain { segment: a, domain: ad },
                Self::DmaDomain { segment: b, domain: bd },
            ) => a == b && ad == bd,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ResourceClaim {
    owner: PciLocation,
    resource: HardwareResource,
    generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResourceLease {
    slot: usize,
    owner: PciLocation,
    generation: u64,
}

/// Fixed-capacity ownership ledger. The caller must serialize access; the
/// kernel boot path is currently single-CPU while PCI ownership is planned.
pub struct ResourceLedger<const N: usize> {
    claims: [Option<ResourceClaim>; N],
    next_generation: u64,
}

impl<const N: usize> ResourceLedger<N> {
    pub const fn new() -> Self {
        Self { claims: [None; N], next_generation: 1 }
    }

    pub fn claim(
        &mut self,
        owner: PciLocation,
        resource: HardwareResource,
    ) -> Result<ResourceLease, DriverError> {
        if owner.device >= 32 || owner.function >= 8 {
            return Err(DriverError::InvalidResource);
        }
        resource.validate()?;
        if self.claims.iter().flatten().any(|claim| claim.resource.conflicts(resource)) {
            return Err(DriverError::ResourceConflict);
        }
        let slot = self.claims.iter().position(Option::is_none)
            .ok_or(DriverError::ResourceTableFull)?;
        let generation = self.next_generation;
        self.next_generation = generation.checked_add(1)
            .ok_or(DriverError::ResourceTableFull)?;
        self.claims[slot] = Some(ResourceClaim { owner, resource, generation });
        Ok(ResourceLease { slot, owner, generation })
    }

    pub fn release(&mut self, lease: ResourceLease) -> Result<(), DriverError> {
        let Some(Some(claim)) = self.claims.get(lease.slot) else {
            return Err(DriverError::StaleLease);
        };
        if claim.owner != lease.owner || claim.generation != lease.generation {
            return Err(DriverError::StaleLease);
        }
        self.claims[lease.slot] = None;
        Ok(())
    }
}

impl<const N: usize> Default for ResourceLedger<N> {
    fn default() -> Self { Self::new() }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitStep {
    InterruptsMasked,
    DeviceQuiesced,
    RegistersConfigured,
    InterruptHandlerInstalled,
    DmaDomainAttached,
    BusMasterEnabled,
}

/// Transaction journal for future native drivers. Hardware actions must only
/// be recorded after successful application; rollback is returned in strict
/// reverse order and does not itself claim hardware cleanup succeeded.
pub struct DriverInitTransaction {
    applied: [Option<InitStep>; MAX_INIT_STEPS],
    length: usize,
    authorized: bool,
}

impl DriverInitTransaction {
    pub fn new(evidence: AuthorizationEvidence) -> Self {
        Self {
            applied: [None; MAX_INIT_STEPS],
            length: 0,
            authorized: authorize_native_driver(evidence).is_ok(),
        }
    }

    pub fn record_applied(&mut self, step: InitStep) -> Result<(), DriverError> {
        if !self.authorized {
            return Err(DriverError::SignatureUnverified);
        }
        let expected = match self.length {
            0 => InitStep::InterruptsMasked,
            1 => InitStep::DeviceQuiesced,
            2 => InitStep::RegistersConfigured,
            3 => InitStep::InterruptHandlerInstalled,
            4 => InitStep::DmaDomainAttached,
            5 => InitStep::BusMasterEnabled,
            _ => return Err(DriverError::RollbackCapacityExceeded),
        };
        if step != expected {
            return Err(DriverError::InvalidInitialization);
        }
        if self.length == MAX_INIT_STEPS {
            return Err(DriverError::RollbackCapacityExceeded);
        }
        self.applied[self.length] = Some(step);
        self.length += 1;
        Ok(())
    }

    pub fn rollback(&mut self) -> [Option<InitStep>; MAX_INIT_STEPS] {
        let mut actions = [None; MAX_INIT_STEPS];
        for index in 0..self.length {
            actions[index] = self.applied[self.length - 1 - index];
        }
        self.applied = [None; MAX_INIT_STEPS];
        self.length = 0;
        self.authorized = false;
        actions
    }
}

/// A report-only boot policy until all trust and isolation backends exist.
pub fn boot_policy() -> (usize, bool, bool) {
    (trusted_registry().len(), false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: PciIdentity = PciIdentity {
        vendor_id: 0x1af4,
        device_id: 0x1050,
        subsystem_vendor_id: 0x1af4,
        subsystem_device_id: 0x1100,
        revision: 1,
        class: 0x03,
        subclass: 0,
        programming_interface: 0,
    };

    const MANIFEST_HASH: [u8; SHA256_BYTES] = [0x5a; SHA256_BYTES];
    const IMAGE_HASH: [u8; SHA256_BYTES] = [0xa5; SHA256_BYTES];

    fn trusted_driver() -> TrustedDriver {
        let manifest = DriverManifest {
            driver_id: 7,
            abi_version: 1,
            hardware: DEVICE,
            image_sha256: IMAGE_HASH,
            manifest_sha256: MANIFEST_HASH,
        };
        TrustedDriver { manifest, pinned_manifest_sha256: MANIFEST_HASH }
    }

    fn complete_dma_evidence() -> DmaIsolationEvidence {
        DmaIsolationEvidence {
            remapping_table_valid: true,
            iommu_unit_enabled: true,
            interrupt_remapping_enabled: true,
            device_group_isolated: true,
            device_domain_attached: true,
            mappings_validated: true,
        }
    }

    #[test]
    fn trusted_registry_requires_complete_hardware_match() {
        let trusted = trusted_driver();
        assert!(find_trusted_driver(&[trusted], DEVICE).is_ok());
        for changed in [
            PciIdentity { vendor_id: DEVICE.vendor_id ^ 1, ..DEVICE },
            PciIdentity { device_id: DEVICE.device_id ^ 1, ..DEVICE },
            PciIdentity { subsystem_vendor_id: DEVICE.subsystem_vendor_id ^ 1, ..DEVICE },
            PciIdentity { subsystem_device_id: DEVICE.subsystem_device_id ^ 1, ..DEVICE },
            PciIdentity { revision: DEVICE.revision ^ 1, ..DEVICE },
            PciIdentity { class: DEVICE.class ^ 1, ..DEVICE },
            PciIdentity { subclass: DEVICE.subclass ^ 1, ..DEVICE },
            PciIdentity {
                programming_interface: DEVICE.programming_interface ^ 1,
                ..DEVICE
            },
        ] {
            assert_eq!(find_trusted_driver(&[trusted], changed), Err(DriverError::NotTrusted));
        }
        assert_eq!(find_trusted_driver(&[], DEVICE), Err(DriverError::NotTrusted));
    }

    #[test]
    fn manifest_and_image_integrity_are_both_pinned() {
        let trusted = trusted_driver();
        let correct = IntegrityEvidence {
            manifest_sha256: MANIFEST_HASH,
            image_sha256: IMAGE_HASH,
        };
        assert_eq!(verify_manifest_integrity(&trusted, &trusted.manifest, correct), Ok(()));

        assert_eq!(
            verify_manifest_integrity(
                &trusted,
                &trusted.manifest,
                IntegrityEvidence { image_sha256: [0; 32], ..correct },
            ),
            Err(DriverError::ImageIntegrityMismatch),
        );
        assert_eq!(
            verify_manifest_integrity(
                &trusted,
                &trusted.manifest,
                IntegrityEvidence { manifest_sha256: [0; 32], ..correct },
            ),
            Err(DriverError::ManifestIntegrityMismatch),
        );
        assert_eq!(
            verify_manifest_integrity(
                &trusted,
                &DriverManifest { driver_id: 8, ..trusted.manifest },
                correct,
            ),
            Err(DriverError::InvalidManifest),
        );
    }

    #[test]
    fn authorization_fails_closed_for_each_missing_gate() {
        let full = AuthorizationEvidence {
            exact_registry_match: true,
            manifest_integrity_verified: true,
            manifest_signature_verified: true,
            exclusive_resources_owned: true,
            dma: complete_dma_evidence(),
        };
        assert_eq!(authorize_native_driver(full), Ok(()));
        let mut missing = full;
        missing.exact_registry_match = false;
        assert_eq!(authorize_native_driver(missing), Err(DriverError::NotTrusted));
        missing = full;
        missing.manifest_integrity_verified = false;
        assert_eq!(
            authorize_native_driver(missing),
            Err(DriverError::ManifestIntegrityMismatch),
        );
        missing = full;
        missing.manifest_signature_verified = false;
        assert_eq!(
            authorize_native_driver(missing),
            Err(DriverError::SignatureUnverified),
        );
        missing = full;
        missing.exclusive_resources_owned = false;
        assert_eq!(
            authorize_native_driver(missing),
            Err(DriverError::ResourceConflict),
        );
        missing = full;
        missing.dma = DmaIsolationEvidence::denies_all();
        assert_eq!(
            authorize_native_driver(missing),
            Err(DriverError::IsolationUnavailable),
        );
        assert!(!native_binding_available());
        assert_eq!(boot_policy(), (0, false, false));
    }

    #[test]
    fn every_dma_isolation_gate_is_required() {
        let full = complete_dma_evidence();
        assert!(full.permits_dma());
        for incomplete in [
            DmaIsolationEvidence { remapping_table_valid: false, ..full },
            DmaIsolationEvidence { iommu_unit_enabled: false, ..full },
            DmaIsolationEvidence { interrupt_remapping_enabled: false, ..full },
            DmaIsolationEvidence { device_group_isolated: false, ..full },
            DmaIsolationEvidence { device_domain_attached: false, ..full },
            DmaIsolationEvidence { mappings_validated: false, ..full },
        ] {
            assert!(!incomplete.permits_dma());
        }
    }

    const DEVICE_A: PciLocation = PciLocation {
        segment: 0, bus: 0, device: 2, function: 0,
    };
    const DEVICE_B: PciLocation = PciLocation {
        segment: 0, bus: 0, device: 3, function: 0,
    };

    #[test]
    fn resource_ledger_rejects_overlaps_and_stale_release() {
        let mut ledger = ResourceLedger::<2>::new();
        let lease = ledger.claim(
            DEVICE_A,
            HardwareResource::Memory { base: 0x1000, length: 0x1000 },
        ).unwrap();
        assert_eq!(
            ledger.claim(
                DEVICE_B,
                HardwareResource::Memory { base: 0x1800, length: 0x1000 },
            ),
            Err(DriverError::ResourceConflict),
        );
        ledger.release(lease).unwrap();
        assert_eq!(ledger.release(lease), Err(DriverError::StaleLease));
        let replacement = ledger.claim(
            DEVICE_B,
            HardwareResource::Memory { base: 0x1000, length: 0x1000 },
        ).unwrap();
        assert_eq!(ledger.release(lease), Err(DriverError::StaleLease));
        ledger.release(replacement).unwrap();
    }

    #[test]
    fn resource_ledger_rejects_bad_ranges_duplicates_and_exhaustion() {
        let mut ledger = ResourceLedger::<1>::new();
        assert_eq!(
            ledger.claim(
                PciLocation { function: 8, ..DEVICE_A },
                HardwareResource::Memory { base: 0x1000, length: 0x1000 },
            ),
            Err(DriverError::InvalidResource),
        );
        assert_eq!(
            ledger.claim(
                DEVICE_A,
                HardwareResource::Memory { base: u64::MAX - 3, length: 8 },
            ),
            Err(DriverError::InvalidResource),
        );
        assert_eq!(
            ledger.claim(
                DEVICE_A,
                HardwareResource::Memory { base: 0, length: 0x1000 },
            ),
            Err(DriverError::InvalidResource),
        );
        assert_eq!(
            ledger.claim(DEVICE_A, HardwareResource::IoPort { base: 0, length: 8 }),
            Err(DriverError::InvalidResource),
        );
        assert_eq!(
            ledger.claim(DEVICE_A, HardwareResource::IoPort { base: 0xffff, length: 2 }),
            Err(DriverError::InvalidResource),
        );
        assert_eq!(
            ledger.claim(DEVICE_A, HardwareResource::Interrupt { vector: 0x0e }),
            Err(DriverError::InvalidResource),
        );
        ledger.claim(DEVICE_A, HardwareResource::Interrupt { vector: 0x41 }).unwrap();
        assert_eq!(
            ledger.claim(DEVICE_B, HardwareResource::Interrupt { vector: 0x41 }),
            Err(DriverError::ResourceConflict),
        );
        assert_eq!(
            ledger.claim(DEVICE_B, HardwareResource::IoPort { base: 0x300, length: 8 }),
            Err(DriverError::ResourceTableFull),
        );
    }

    #[test]
    fn initialization_never_records_without_authorization_and_rolls_back_lifo() {
        let mut denied = DriverInitTransaction::new(AuthorizationEvidence {
            exact_registry_match: true,
            manifest_integrity_verified: true,
            manifest_signature_verified: false,
            exclusive_resources_owned: true,
            dma: complete_dma_evidence(),
        });
        assert_eq!(
            denied.record_applied(InitStep::BusMasterEnabled),
            Err(DriverError::SignatureUnverified),
        );
        let mut transaction = DriverInitTransaction::new(AuthorizationEvidence {
            exact_registry_match: true,
            manifest_integrity_verified: true,
            manifest_signature_verified: true,
            exclusive_resources_owned: true,
            dma: complete_dma_evidence(),
        });
        assert_eq!(
            transaction.record_applied(InitStep::DeviceQuiesced),
            Err(DriverError::InvalidInitialization),
        );
        transaction.record_applied(InitStep::InterruptsMasked).unwrap();
        transaction.record_applied(InitStep::DeviceQuiesced).unwrap();
        transaction.record_applied(InitStep::RegistersConfigured).unwrap();
        transaction.record_applied(InitStep::InterruptHandlerInstalled).unwrap();
        transaction.record_applied(InitStep::DmaDomainAttached).unwrap();
        transaction.record_applied(InitStep::BusMasterEnabled).unwrap();
        assert_eq!(
            transaction.rollback(),
            [
                Some(InitStep::BusMasterEnabled),
                Some(InitStep::DmaDomainAttached),
                Some(InitStep::InterruptHandlerInstalled),
                Some(InitStep::RegistersConfigured),
                Some(InitStep::DeviceQuiesced),
                Some(InitStep::InterruptsMasked),
                None, None,
            ],
        );
        assert_eq!(
            transaction.record_applied(InitStep::DeviceQuiesced),
            Err(DriverError::SignatureUnverified),
        );
    }
}
