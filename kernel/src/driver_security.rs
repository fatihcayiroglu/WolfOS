//! Fail-closed driver trust and hardware ownership policy.
//!
//! This module is policy-only: it does not load images, accept signatures in
//! the boot path, program an IOMMU, enable PCI bus mastering, or initialize
//! native drivers.
//! Package integrity uses SHA-256 over supplied bytes; this does not establish
//! authenticity. No verifier is wired into the boot path, so native binding
//! stays disabled regardless of device discovery.

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

#[path = "driver_release.rs"]
pub(crate) mod driver_release;
#[path = "driver_admission.rs"]
pub(crate) mod driver_admission;
// Read only by the VT-d proofs today; no production path observes a unit.
#[cfg_attr(not(test), allow(dead_code))]
#[path = "vtd_isolation.rs"]
pub(crate) mod vtd_isolation;
#[cfg(test)]
#[path = "dma_protection.rs"]
mod dma_protection;
#[cfg(test)]
#[path = "acpi_tables.rs"]
mod acpi_tables;
#[allow(dead_code)]
#[cfg(test)]
#[path = "iommu_backend.rs"]
mod iommu_backend;

pub const SHA256_BYTES: usize = 32;
pub const MAX_INIT_STEPS: usize = 8;
pub const CANONICAL_MANIFEST_BYTES: usize = 62;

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
    pub signing_key_id: u32,
    pub release_sequence: u64,
    pub hardware: PciIdentity,
    pub image_sha256: [u8; SHA256_BYTES],
    pub manifest_sha256: [u8; SHA256_BYTES],
}

impl DriverManifest {
    pub fn canonical_bytes(&self) -> [u8; CANONICAL_MANIFEST_BYTES] {
        let mut bytes = [0; CANONICAL_MANIFEST_BYTES];
        let mut offset = 0;
        bytes[offset..offset + 4].copy_from_slice(&self.driver_id.to_le_bytes());
        offset += 4;
        bytes[offset..offset + 2].copy_from_slice(&self.abi_version.to_le_bytes());
        offset += 2;
        bytes[offset..offset + 4].copy_from_slice(&self.signing_key_id.to_le_bytes());
        offset += 4;
        bytes[offset..offset + 8].copy_from_slice(&self.release_sequence.to_le_bytes());
        offset += 8;
        for field in [
            self.hardware.vendor_id,
            self.hardware.device_id,
            self.hardware.subsystem_vendor_id,
            self.hardware.subsystem_device_id,
        ] {
            bytes[offset..offset + 2].copy_from_slice(&field.to_le_bytes());
            offset += 2;
        }
        bytes[offset..offset + 4].copy_from_slice(&[
            self.hardware.revision,
            self.hardware.class,
            self.hardware.subclass,
            self.hardware.programming_interface,
        ]);
        offset += 4;
        bytes[offset..].copy_from_slice(&self.image_sha256);
        bytes
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrustedSigningKey {
    key_id: u32,
    public_key: [u8; 32],
}

/// Empty until reviewed public keys are explicitly provisioned.
pub const TRUSTED_SIGNING_KEYS: [TrustedSigningKey; 0] = [];

pub fn trusted_signing_keys() -> &'static [TrustedSigningKey] {
    &TRUSTED_SIGNING_KEYS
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
    IncompatibleAbi,
    ManifestIntegrityMismatch,
    ImageIntegrityMismatch,
    SignatureUnverified,
    RollbackUnverified,
    IsolationUnavailable,
    ResourceConflict,
    ResourceTableFull,
    InvalidResource,
    StaleLease,
    InvalidInitialization,
    RollbackCapacityExceeded,
}

/// Require a unique match across the complete PCI identity tuple.
pub fn find_trusted_driver<'a>(
    registry: &'a [TrustedDriver],
    hardware: PciIdentity,
) -> Result<&'a TrustedDriver, DriverError> {
    let mut matches = registry
        .iter()
        .filter(|entry| entry.manifest.hardware == hardware);
    let entry = matches.next().ok_or(DriverError::NotTrusted)?;
    if matches.next().is_some() {
        return Err(DriverError::NotTrusted);
    }
    Ok(entry)
}

pub fn trusted_registry() -> &'static [TrustedDriver] {
    &TRUSTED_DRIVERS
}

fn sha256(bytes: &[u8]) -> [u8; SHA256_BYTES] {
    Sha256::digest(bytes).into()
}

fn verify_signature_with_key(
    key: &TrustedSigningKey,
    message: &[u8],
    signature: &[u8; 64],
) -> Result<(), DriverError> {
    if key.key_id == 0 || key.public_key.iter().all(|byte| *byte == 0) {
        return Err(DriverError::SignatureUnverified);
    }
    let verifying_key =
        VerifyingKey::from_bytes(&key.public_key).map_err(|_| DriverError::SignatureUnverified)?;
    let signature = Signature::from_bytes(signature);
    verifying_key
        .verify_strict(message, &signature)
        .map_err(|_| DriverError::SignatureUnverified)
}

fn verify_manifest_signature_with_keys(
    keys: &[TrustedSigningKey],
    trusted: &TrustedDriver,
    manifest_bytes: &[u8],
    signature: &[u8; 64],
) -> Result<(), DriverError> {
    let canonical_manifest = trusted.manifest.canonical_bytes();
    if manifest_bytes != &canonical_manifest[..] {
        return Err(DriverError::InvalidManifest);
    }
    let mut matches = keys
        .iter()
        .filter(|key| key.key_id == trusted.manifest.signing_key_id);
    let key = matches.next().ok_or(DriverError::SignatureUnverified)?;
    if matches.next().is_some() {
        return Err(DriverError::SignatureUnverified);
    }
    verify_signature_with_key(key, manifest_bytes, signature)
}

/// Verify only with the explicit production key registry. An empty registry
/// rejects every signature; successful verification is not wired to binding.
pub fn verify_manifest_signature(
    trusted: &TrustedDriver,
    manifest_bytes: &[u8],
    signature: &[u8; 64],
) -> Result<(), DriverError> {
    if trusted.manifest.signing_key_id == 0 || trusted.manifest.release_sequence == 0 {
        return Err(DriverError::InvalidManifest);
    }
    verify_manifest_signature_with_keys(
        trusted_signing_keys(),
        trusted,
        manifest_bytes,
        signature,
    )
}

/// Verify parsed manifest fields and the complete package byte streams.
/// The manifest hash is over the fixed-width canonical encoding, which omits
/// its own hash field but includes the pinned image digest.
pub fn verify_package_integrity(
    trusted: &TrustedDriver,
    presented: &DriverManifest,
    manifest_bytes: &[u8],
    image_bytes: &[u8],
) -> Result<(), DriverError> {
    if trusted.manifest.driver_id == 0
        || trusted.manifest.abi_version == 0
        || trusted.manifest.signing_key_id == 0
        || trusted.manifest.release_sequence == 0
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
    let canonical_manifest = trusted.manifest.canonical_bytes();
    if manifest_bytes != &canonical_manifest[..] {
        return Err(DriverError::InvalidManifest);
    }
    if trusted.pinned_manifest_sha256 != trusted.manifest.manifest_sha256
        || sha256(manifest_bytes) != trusted.pinned_manifest_sha256
    {
        return Err(DriverError::ManifestIntegrityMismatch);
    }
    if sha256(image_bytes) != trusted.manifest.image_sha256 {
        return Err(DriverError::ImageIntegrityMismatch);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct DriverPackage<'a> {
    pub manifest: &'a DriverManifest,
    pub manifest_bytes: &'a [u8],
    pub image_bytes: &'a [u8],
    pub signature: &'a [u8; 64],
}

/// Carries the exact signed manifest and immutable verified image for later
/// admission stages, including persistent release-sequence authorization.
#[cfg_attr(test, derive(Debug))]
pub struct VerifiedDriverPackage<'a> {
    manifest: &'a DriverManifest,
    image: &'a [u8],
}

impl<'a> VerifiedDriverPackage<'a> {
    pub const fn manifest(&self) -> &'a DriverManifest {
        self.manifest
    }

    pub const fn image(&self) -> &'a [u8] {
        self.image
    }
}

/// Authenticate a package selected for an exact hardware identity and the
/// active loader ABI. The caller must still obtain authorization to bind.
pub fn verify_driver_package<'a>(
    hardware: PciIdentity,
    loader_abi: u16,
    package: DriverPackage<'a>,
) -> Result<VerifiedDriverPackage<'a>, DriverError> {
    verify_driver_package_with_registries(
        trusted_registry(),
        trusted_signing_keys(),
        hardware,
        loader_abi,
        package,
    )
}

fn verify_driver_package_with_registries<'a>(
    drivers: &[TrustedDriver],
    keys: &[TrustedSigningKey],
    hardware: PciIdentity,
    loader_abi: u16,
    package: DriverPackage<'a>,
) -> Result<VerifiedDriverPackage<'a>, DriverError> {
    let driver = find_trusted_driver(drivers, hardware)?;
    if loader_abi == 0 || driver.manifest.abi_version != loader_abi {
        return Err(DriverError::IncompatibleAbi);
    }
    verify_package_integrity(
        driver,
        package.manifest,
        package.manifest_bytes,
        package.image_bytes,
    )?;
    verify_manifest_signature_with_keys(keys, driver, package.manifest_bytes, package.signature)?;
    Ok(VerifiedDriverPackage {
        manifest: package.manifest,
        image: package.image_bytes,
    })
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

    // Reported by the VT-d proofs only; the binding gate uses permits_dma.
    #[cfg_attr(not(test), allow(dead_code))]
    /// The properties in a fixed order: remapping table, unit, interrupt
    /// remapping, group isolation, domain attached, mappings validated.
    pub const fn flags(self) -> [bool; 6] {
        [
            self.remapping_table_valid,
            self.iommu_unit_enabled,
            self.interrupt_remapping_enabled,
            self.device_group_isolated,
            self.device_domain_attached,
            self.mappings_validated,
        ]
    }

    #[cfg_attr(not(test), allow(dead_code))]
    /// The first property, in `flags` order, that is missing.
    pub const fn first_missing(self) -> Option<&'static str> {
        const NAMES: [&str; 6] = [
            "remapping_table_valid",
            "iommu_unit_enabled",
            "interrupt_remapping_enabled",
            "device_group_isolated",
            "device_domain_attached",
            "mappings_validated",
        ];
        let flags = self.flags();
        let mut index = 0;
        while index < flags.len() {
            if !flags[index] {
                return Some(NAMES[index]);
            }
            index += 1;
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuthorizationEvidence {
    exact_registry_match: bool,
    manifest_integrity_verified: bool,
    manifest_signature_verified: bool,
    release_sequence_verified: bool,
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
    if !evidence.release_sequence_verified {
        return Err(DriverError::RollbackUnverified);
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
        if let HardwareResource::DmaDomain { segment, .. } = resource {
            if segment != owner.segment {
                return Err(DriverError::InvalidResource);
            }
            if self.claims.iter().flatten().any(|claim| {
                claim.owner == owner && matches!(claim.resource, HardwareResource::DmaDomain { .. })
            }) {
                return Err(DriverError::ResourceConflict);
            }
        }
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

pub struct RollbackPlan {
    actions: [Option<InitStep>; MAX_INIT_STEPS],
    length: usize,
    completed: usize,
}

impl RollbackPlan {
    pub fn next_action(&self) -> Option<InitStep> {
        if self.completed < self.length {
            self.actions[self.completed]
        } else {
            None
        }
    }

    pub fn record_completed(&mut self, step: InitStep) -> Result<(), DriverError> {
        if self.next_action() != Some(step) {
            return Err(DriverError::InvalidInitialization);
        }
        self.completed += 1;
        Ok(())
    }

    pub const fn is_complete(&self) -> bool {
        self.completed == self.length
    }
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

    pub fn rollback(&mut self) -> RollbackPlan {
        let mut actions = [None; MAX_INIT_STEPS];
        for index in 0..self.length {
            actions[index] = self.applied[self.length - 1 - index];
        }
        let plan = RollbackPlan {
            actions,
            length: self.length,
            completed: 0,
        };
        self.applied = [None; MAX_INIT_STEPS];
        self.length = 0;
        self.authorized = false;
        plan
    }
}

/// A report-only boot policy until all trust and isolation backends exist.
pub fn boot_policy() -> (usize, bool, bool) {
    (trusted_registry().len(), false, false)
}

/// Bounded anti-rollback bookkeeping for driver initialization progress.
///
/// This type does not provide persistence or authentication. A caller must
/// authenticate stored data before constructing a ledger and serialize access.
#[derive(Clone, Copy, Debug, Default)]
pub struct RollbackLedger {
    /// Entries are append-only and ordered from oldest to newest.
    entries: [u64; 8],
    /// Count of valid entries (0 = empty, 8 = full).
    count: u8,
}

impl RollbackLedger {
    const fn new() -> Self {
        Self { entries: [0; 8], count: 0 }
    }

    /// Verify every entry and return the newest trusted driver and init step.
    /// Any malformed, untrusted, duplicate or regressed entry invalidates the
    /// complete ledger instead of being hidden by another trusted entry.
    pub fn verify_entry(&self, registry: &[TrustedDriver]) -> (bool, u32, u8) {
        let count = usize::from(self.count);
        let Some(entries) = self.entries.get(..count) else {
            return (false, 0, 0);
        };
        let Some(newest) = entries.last().copied() else {
            return (false, 0, 0);
        };

        for (index, entry) in entries.iter().copied().enumerate() {
            let driver_id = (entry >> 8) as u32;
            let step = (entry & 0xff) as u8;
            if driver_id == 0
                || step == 0
                || step > 5
                || !registry.iter().any(|driver| driver.manifest.driver_id == driver_id)
                || entries[..index].iter().any(|previous| {
                    let previous_id = (previous >> 8) as u32;
                    let previous_step = (previous & 0xff) as u8;
                    previous_id == driver_id && previous_step >= step
                })
            {
                return (false, 0, 0);
            }
        }

        (true, (newest >> 8) as u32, (newest & 0xff) as u8)
    }

    /// Append an init record supplied by an authenticated storage caller.
    /// Reject stale per-driver progress and leave a full ledger unchanged.
    pub fn record_init(&mut self, driver_id: u32, step: u8) -> Result<(), DriverError> {
        if driver_id == 0 || step == 0 || step > 5 {
            return Err(DriverError::InvalidInitialization);
        }
        let index = usize::from(self.count);
        {
            let entries = self
                .entries
                .get(..index)
                .ok_or(DriverError::RollbackCapacityExceeded)?;
            if entries.iter().any(|entry| {
                let recorded_id = (entry >> 8) as u32;
                let recorded_step = (entry & 0xff) as u8;
                recorded_id == driver_id && recorded_step >= step
            }) {
                return Err(DriverError::RollbackUnverified);
            }
        }
        let slot = self
            .entries
            .get_mut(index)
            .ok_or(DriverError::RollbackCapacityExceeded)?;
        *slot = u64::from(driver_id) << 8 | u64::from(step);
        self.count += 1;
        Ok(())
    }
}

/// Verification result from rollback ledger entry inspection.
pub struct RollbackVerification {
    /// True if a trusted entry was found
    pub valid: bool,
    /// Driver ID of the found entry (0 = not found)
    pub driver_id: u32,
    /// Release sequence of the found entry (0 = not found)
    pub step: u8,
}

/// Inspect the rollback ledger against a trusted driver registry.
/// Returns the first trusted entry found, or VerificationError if none match.
pub fn inspect_rollback_ledger(ledger: &RollbackLedger, registry: &[TrustedDriver]) -> RollbackVerification {
    let (valid, driver_id, step) = ledger.verify_entry(registry);
    RollbackVerification {
        valid,
        driver_id,
        step,
    }
}

#[cfg(test)]
mod rollback_ledger_tests {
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

    const IMAGE_BYTES: &[u8] = b"trusted test driver bytes";

    fn trusted_driver() -> TrustedDriver {
        let mut manifest = DriverManifest {
            driver_id: 7,
            abi_version: 1,
            signing_key_id: 1,
            release_sequence: 1,
            hardware: DEVICE,
            image_sha256: sha256(IMAGE_BYTES),
            manifest_sha256: [0; SHA256_BYTES],
        };
        manifest.manifest_sha256 = sha256(&manifest.canonical_bytes());
        TrustedDriver {
            manifest,
            pinned_manifest_sha256: manifest.manifest_sha256,
        }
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
    fn rollback_ledger_verification_entry_returns_trusted_driver() {
        let mut ledger = RollbackLedger::new();
        assert_eq!(ledger.verify_entry(&[]), (false, 0, 0));

        let driver = trusted_driver();
        ledger.record_init(driver.manifest.driver_id, 3).unwrap();
        assert_eq!(ledger.verify_entry(&[driver]), (true, 7, 3));
    }

    #[test]
    fn rollback_ledger_verification_returns_false_for_untrusted_driver() {
        let mut ledger = RollbackLedger::new();
        ledger.record_init(99, 2).unwrap();
        assert_eq!(ledger.verify_entry(&[trusted_driver()]), (false, 0, 0));
    }

    #[test]
    fn rollback_ledger_verification_rejects_any_untrusted_entry() {
        let driver = trusted_driver();
        let mut ledger = RollbackLedger::new();
        ledger.record_init(driver.manifest.driver_id, 1).unwrap();
        ledger.record_init(99, 1).unwrap();
        assert_eq!(ledger.verify_entry(&[driver]), (false, 0, 0));
    }

    #[test]
    fn rollback_ledger_record_init_with_valid_step() {
        let driver = trusted_driver();
        let mut ledger = RollbackLedger::new();
        ledger.record_init(driver.manifest.driver_id, 4).unwrap();
        assert_eq!(ledger.verify_entry(&[driver]), (true, 7, 4));
    }

    #[test]
    fn rollback_ledger_record_init_rejects_invalid_driver_and_steps() {
        let mut ledger = RollbackLedger::new();
        for (driver_id, step) in [(0, 1), (1, 0), (1, 6)] {
            assert_eq!(
                ledger.record_init(driver_id, step),
                Err(DriverError::InvalidInitialization)
            );
        }
        assert_eq!(ledger.verify_entry(&[trusted_driver()]), (false, 0, 0));
    }

    #[test]
    fn rollback_ledger_capacity_exceeded() {
        let mut ledger = RollbackLedger::new();
        for driver_id in 1..=8 {
            ledger.record_init(driver_id, 1).unwrap();
        }
        let before = ledger;
        assert_eq!(
            ledger.record_init(9, 1),
            Err(DriverError::RollbackCapacityExceeded)
        );
        assert_eq!(ledger.entries, before.entries);
        assert_eq!(ledger.count, before.count);
    }

    #[test]
    fn rollback_ledger_inspect_ledger_returns_verification() {
        let driver = trusted_driver();
        let mut ledger = RollbackLedger::new();
        ledger.record_init(driver.manifest.driver_id, 5).unwrap();
        let verification = inspect_rollback_ledger(&ledger, &[driver]);
        assert!(verification.valid);
        assert_eq!(verification.driver_id, 7);
        assert_eq!(verification.step, 5);
    }

    #[test]
    fn rollback_ledger_inspect_ledger_no_trusted_match() {
        let mut ledger = RollbackLedger::new();
        ledger.record_init(42, 1).unwrap();
        let verification = inspect_rollback_ledger(&ledger, &[]);
        assert!(!verification.valid);
        assert_eq!(verification.driver_id, 0);
        assert_eq!(verification.step, 0);
    }

    #[test]
    fn rollback_ledger_monotonic_sequence_enforcement() {
        let driver = trusted_driver();
        let mut ledger = RollbackLedger::new();
        ledger.record_init(driver.manifest.driver_id, 1).unwrap();
        ledger.record_init(driver.manifest.driver_id, 2).unwrap();
        assert_eq!(
            ledger.record_init(driver.manifest.driver_id, 1),
            Err(DriverError::RollbackUnverified)
        );
        assert_eq!(ledger.verify_entry(&[driver]), (true, 7, 2));
    }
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

    const IMAGE_BYTES: &[u8] = b"trusted test driver bytes";

    fn trusted_driver() -> TrustedDriver {
        let mut manifest = DriverManifest {
            driver_id: 7,
            abi_version: 1,
            signing_key_id: 1,
            release_sequence: 1,
            hardware: DEVICE,
            image_sha256: sha256(IMAGE_BYTES),
            manifest_sha256: [0; SHA256_BYTES],
        };
        manifest.manifest_sha256 = sha256(&manifest.canonical_bytes());
        TrustedDriver {
            manifest,
            pinned_manifest_sha256: manifest.manifest_sha256,
        }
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
    fn trusted_registry_rejects_duplicate_hardware_matches_in_any_order() {
        let trusted = trusted_driver();
        let mut conflict = trusted;
        conflict.manifest.driver_id += 1;
        for registry in [[trusted, conflict], [conflict, trusted], [trusted, trusted]] {
            assert_eq!(
                find_trusted_driver(&registry, DEVICE),
                Err(DriverError::NotTrusted),
            );
        }

        conflict.manifest.hardware.device_id ^= 1;
        assert_eq!(
            find_trusted_driver(&[conflict, trusted], DEVICE),
            Ok(&trusted),
        );
    }

    #[test]
    fn package_admission_binds_hardware_abi_signature_and_exact_image() {
        use ed25519_dalek::{Signer, SigningKey};

        let signing = SigningKey::from_bytes(&[37; 32]);
        let key = TrustedSigningKey {
            key_id: 1,
            public_key: signing.verifying_key().to_bytes(),
        };
        let driver = trusted_driver();
        let manifest_bytes = driver.manifest.canonical_bytes();
        let signature = signing.sign(&manifest_bytes).to_bytes();
        let package = DriverPackage {
            manifest: &driver.manifest,
            manifest_bytes: &manifest_bytes,
            image_bytes: IMAGE_BYTES,
            signature: &signature,
        };
        let verify = |hardware, abi, package| {
            verify_driver_package_with_registries(&[driver], &[key], hardware, abi, package)
        };
        let admitted = verify(DEVICE, 1, package).unwrap();
        assert_eq!(admitted.manifest(), &driver.manifest);
        assert!(core::ptr::eq(admitted.image(), IMAGE_BYTES));
        for abi in [0, 2] {
            assert_eq!(verify(DEVICE, abi, package).unwrap_err(), DriverError::IncompatibleAbi);
        }
        let other_device = PciIdentity { revision: DEVICE.revision ^ 1, ..DEVICE };
        assert_eq!(verify(other_device, 1, package).unwrap_err(), DriverError::NotTrusted);
        let other_image = DriverPackage { image_bytes: b"other image", ..package };
        assert_eq!(verify(DEVICE, 1, other_image).unwrap_err(), DriverError::ImageIntegrityMismatch);
        let other_signature = signing.sign(b"other manifest").to_bytes();
        let wrong_signature = DriverPackage { signature: &other_signature, ..package };
        assert_eq!(verify(DEVICE, 1, wrong_signature).unwrap_err(), DriverError::SignatureUnverified);
        assert_eq!(
            verify_driver_package_with_registries(&[driver], &[], DEVICE, 1, package).unwrap_err(),
            DriverError::SignatureUnverified,
        );
        assert_eq!(verify_driver_package(DEVICE, 1, package).unwrap_err(), DriverError::NotTrusted);
    }

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256(b""),
            [
                0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14,
                0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9, 0x24,
                0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c,
                0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
            ],
        );
        assert_eq!(
            sha256(b"abc"),
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea,
                0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
                0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c,
                0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
            ],
        );
        assert_eq!(
            sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            [
                0x24, 0x8d, 0x6a, 0x61, 0xd2, 0x06, 0x38, 0xb8,
                0xe5, 0xc0, 0x26, 0x93, 0x0c, 0x3e, 0x60, 0x39,
                0xa3, 0x3c, 0xe4, 0x59, 0x64, 0xff, 0x21, 0x67,
                0xf6, 0xec, 0xed, 0xd4, 0x19, 0xdb, 0x06, 0xc1,
            ],
        );
    }

    #[test]
    fn ed25519_strictly_verifies_only_the_exact_trusted_manifest() {
        use ed25519_dalek::{Signer, SigningKey};

        const TEST_SEED: [u8; 32] = [
            0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60,
            0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c, 0xc4,
            0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19,
            0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae, 0x7f, 0x60,
        ];
        let signing_key = SigningKey::from_bytes(&TEST_SEED);
        let key = TrustedSigningKey {
            key_id: 1,
            public_key: signing_key.verifying_key().to_bytes(),
        };
        let trusted = trusted_driver();
        let manifest_bytes = trusted.manifest.canonical_bytes();
        let signature = signing_key.sign(&manifest_bytes).to_bytes();
        assert_eq!(
            verify_manifest_signature_with_keys(
                &[key],
                &trusted,
                &manifest_bytes,
                &signature,
            ),
            Ok(()),
        );
        assert_eq!(
            verify_manifest_signature_with_keys(
                &[key],
                &trusted,
                b"forged manifest",
                &signature,
            ),
            Err(DriverError::InvalidManifest),
        );
        let mut forged_signature = signature;
        forged_signature[0] ^= 1;
        assert_eq!(
            verify_manifest_signature_with_keys(
                &[key],
                &trusted,
                &manifest_bytes,
                &forged_signature,
            ),
            Err(DriverError::SignatureUnverified),
        );
        assert_eq!(
            verify_manifest_signature(&trusted, &manifest_bytes, &signature),
            Err(DriverError::SignatureUnverified),
        );
        assert!(trusted_signing_keys().is_empty());
        assert_eq!(
            verify_manifest_signature_with_keys(&[], &trusted, &manifest_bytes, &signature),
            Err(DriverError::SignatureUnverified),
        );
        let unknown_key = TrustedSigningKey { key_id: 2, ..key };
        assert_eq!(
            verify_manifest_signature_with_keys(
                &[unknown_key],
                &trusted,
                &manifest_bytes,
                &signature,
            ),
            Err(DriverError::SignatureUnverified),
        );
        let other_signing_key = SigningKey::from_bytes(&[42; 32]);
        let conflicting_key = TrustedSigningKey {
            public_key: other_signing_key.verifying_key().to_bytes(),
            ..key
        };
        for keys in [[key, conflicting_key], [conflicting_key, key], [key, key]] {
            assert_eq!(
                verify_manifest_signature_with_keys(&keys, &trusted, &manifest_bytes, &signature),
                Err(DriverError::SignatureUnverified),
            );
        }
        assert_eq!(
            verify_manifest_signature_with_keys(
                &[unknown_key, key],
                &trusted,
                &manifest_bytes,
                &signature,
            ),
            Ok(()),
        );
    }

    #[test]
    fn ed25519_verifies_rfc8032_known_answer() {
        let key = TrustedSigningKey {
            key_id: 1,
            public_key: [
                0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7,
                0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a,
                0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25,
                0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a,
            ],
        };
        let signature = [
            0xe5, 0x56, 0x43, 0x00, 0xc3, 0x60, 0xac, 0x72,
            0x90, 0x86, 0xe2, 0xcc, 0x80, 0x6e, 0x82, 0x8a,
            0x84, 0x87, 0x7f, 0x1e, 0xb8, 0xe5, 0xd9, 0x74,
            0xd8, 0x73, 0xe0, 0x65, 0x22, 0x49, 0x01, 0x55,
            0x5f, 0xb8, 0x82, 0x15, 0x90, 0xa3, 0x3b, 0xac,
            0xc6, 0x1e, 0x39, 0x70, 0x1c, 0xf9, 0xb4, 0x6b,
            0xd2, 0x5b, 0xf5, 0xf0, 0x59, 0x5b, 0xbe, 0x24,
            0x65, 0x51, 0x41, 0x43, 0x8e, 0x7a, 0x10, 0x0b,
        ];
        assert_eq!(verify_signature_with_key(&key, b"", &signature), Ok(()));
        let mut forged = signature;
        forged[0] ^= 1;
        assert_eq!(
            verify_signature_with_key(&key, b"", &forged),
            Err(DriverError::SignatureUnverified),
        );
    }

    #[test]
    fn manifest_and_image_integrity_are_computed_from_bytes() {
        let trusted = trusted_driver();
        let manifest_bytes = trusted.manifest.canonical_bytes();
        assert_eq!(
            verify_package_integrity(
                &trusted,
                &trusted.manifest,
                &manifest_bytes,
                IMAGE_BYTES,
            ),
            Ok(()),
        );

        assert_eq!(
            verify_package_integrity(
                &trusted,
                &trusted.manifest,
                &manifest_bytes,
                b"forged driver bytes",
            ),
            Err(DriverError::ImageIntegrityMismatch),
        );
        assert_eq!(
            verify_package_integrity(
                &trusted,
                &trusted.manifest,
                b"forged manifest bytes",
                IMAGE_BYTES,
            ),
            Err(DriverError::InvalidManifest),
        );
        let forged_manifest = DriverManifest {
            manifest_sha256: [0x5a; SHA256_BYTES],
            ..trusted.manifest
        };
        let forged_trust = TrustedDriver {
            manifest: forged_manifest,
            pinned_manifest_sha256: forged_manifest.manifest_sha256,
        };
        let forged_manifest_bytes = forged_manifest.canonical_bytes();
        assert_eq!(
            verify_package_integrity(
                &forged_trust,
                &forged_manifest,
                &forged_manifest_bytes,
                IMAGE_BYTES,
            ),
            Err(DriverError::ManifestIntegrityMismatch),
        );
        assert_eq!(
            verify_package_integrity(
                &trusted,
                &DriverManifest { driver_id: 8, ..trusted.manifest },
                &manifest_bytes,
                IMAGE_BYTES,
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
            release_sequence_verified: true,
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
        missing.release_sequence_verified = false;
        assert_eq!(
            authorize_native_driver(missing),
            Err(DriverError::RollbackUnverified),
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
    fn dma_domains_are_exclusive_to_one_pci_device() {
        let mut ledger = ResourceLedger::<4>::new();
        let first = HardwareResource::DmaDomain { segment: DEVICE_A.segment, domain: 7 };
        let lease = ledger.claim(DEVICE_A, first).unwrap();
        assert_eq!(
            ledger.claim(
                DEVICE_A,
                HardwareResource::DmaDomain { segment: DEVICE_A.segment, domain: 8 },
            ),
            Err(DriverError::ResourceConflict),
        );
        assert_eq!(
            ledger.claim(DEVICE_B, first),
            Err(DriverError::ResourceConflict),
        );
        assert!(
            ledger.claim(
                DEVICE_B,
                HardwareResource::DmaDomain { segment: DEVICE_B.segment, domain: 8 },
            ).is_ok(),
        );
        assert_eq!(
            ledger.claim(
                DEVICE_A,
                HardwareResource::DmaDomain { segment: DEVICE_A.segment + 1, domain: 9 },
            ),
            Err(DriverError::InvalidResource),
        );
        ledger.release(lease).unwrap();
        assert!(ledger.claim(DEVICE_A, first).is_ok());
    }

    #[test]
    fn initialization_never_records_without_authorization_and_rolls_back_lifo() {
        let mut denied = DriverInitTransaction::new(AuthorizationEvidence {
            exact_registry_match: true,
            manifest_integrity_verified: true,
            manifest_signature_verified: false,
            release_sequence_verified: true,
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
            release_sequence_verified: true,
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
        let mut rollback = transaction.rollback();
        assert!(!rollback.is_complete());
        assert_eq!(rollback.next_action(), Some(InitStep::BusMasterEnabled));
        assert_eq!(
            rollback.record_completed(InitStep::DmaDomainAttached),
            Err(DriverError::InvalidInitialization),
        );
        for step in [
            InitStep::BusMasterEnabled,
            InitStep::DmaDomainAttached,
            InitStep::InterruptHandlerInstalled,
            InitStep::RegistersConfigured,
            InitStep::DeviceQuiesced,
            InitStep::InterruptsMasked,
        ] {
            assert_eq!(rollback.next_action(), Some(step));
            rollback.record_completed(step).unwrap();
        }
        assert!(rollback.is_complete());
        assert_eq!(rollback.next_action(), None);
        assert_eq!(
            transaction.record_applied(InitStep::DeviceQuiesced),
            Err(DriverError::SignatureUnverified),
        );
    }
}
