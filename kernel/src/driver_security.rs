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
/// The native-driver lifecycle supervisor (restart policy, watchdog,
/// fault attribution). No driver is ever bound in production, so only
/// the host tests run it (ADR-0327).
#[cfg(test)]
#[path = "driver_lifecycle.rs"]
pub(crate) mod driver_lifecycle;
#[path = "driver_admission.rs"]
pub(crate) mod driver_admission;
// Read by the boot DMA isolation map (ADR-0319) and the VT-d proofs.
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
#[cfg(test)]
#[path = "iommu_probe_plan.rs"]
mod iommu_probe_plan;
#[allow(dead_code)]
#[cfg(test)]
#[path = "vtd_ir.rs"]
mod vtd_ir;
#[allow(dead_code)]
#[cfg(test)]
#[path = "amdvi_ir.rs"]
mod amdvi_ir;
#[allow(dead_code)]
#[cfg(test)]
#[path = "ioapic_rte.rs"]
mod ioapic_rte;
#[cfg(test)]
#[path = "tpm_tis.rs"]
mod tpm_tis;
#[cfg(test)]
#[path = "tpm_nv.rs"]
mod tpm_nv;
#[cfg(test)]
#[path = "tpm_crb.rs"]
mod tpm_crb;

pub const SHA256_BYTES: usize = 32;
#[cfg(test)]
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

impl PciIdentity {
    /// Decode the exact identity tuple from three aligned PCI configuration
    /// dwords: offset 0x00 (vendor/device), offset 0x08
    /// (revision/class/subclass/programming interface) and offset 0x2C
    /// (subsystem vendor/device). This is the selection-grade identity used
    /// by [`select_driver`]; vendor/device alone never selects a driver.
    pub const fn from_config_words(
        id_word: u32,
        revision_and_class: u32,
        subsystem_word: u32,
    ) -> Self {
        Self {
            vendor_id: id_word as u16,
            device_id: (id_word >> 16) as u16,
            subsystem_vendor_id: subsystem_word as u16,
            subsystem_device_id: (subsystem_word >> 16) as u16,
            revision: revision_and_class as u8,
            class: (revision_and_class >> 24) as u8,
            subclass: (revision_and_class >> 16) as u8,
            programming_interface: (revision_and_class >> 8) as u8,
        }
    }

    /// The three configuration dwords [`Self::from_config_words`] decodes
    /// this tuple from. Host-test fixtures only.
    #[cfg(test)]
    pub(crate) const fn config_words(self) -> (u32, u32, u32) {
        (
            self.vendor_id as u32 | (self.device_id as u32) << 16,
            self.revision as u32
                | (self.programming_interface as u32) << 8
                | (self.subclass as u32) << 16
                | (self.class as u32) << 24,
            self.subsystem_vendor_id as u32 | (self.subsystem_device_id as u32) << 16,
        )
    }

    /// An absent or malformed vendor ID can never be a real device, so it
    /// can never select a trusted driver. Subsystem IDs legitimately vary
    /// (including zero on some integrated devices) and stay part of the
    /// exact tuple rather than being rejected here.
    pub const fn is_well_formed(self) -> bool {
        self.vendor_id != 0 && self.vendor_id != u16::MAX
    }
}

/// Decode the PCI header type (config offset 0x0C, byte at 0x0E, low 7
/// bits; bit 7 is the multifunction flag and is masked off). Only type 0
/// headers carry subsystem registers at 0x2C, so discovery validates
/// this before interpreting that offset. Host-tested here; `pci.rs`
/// calls this exact function.
pub const fn pci_header_type(config_word_0c: u32) -> u8 {
    ((config_word_0c >> 16) as u8) & 0x7f
}

/// One display device as seen by PCI discovery: the exact identity
/// tuple paired with the segment/BDF it was read from, in a single
/// record, so driver binding consumes the discovery pairing instead of
/// reassembling identity and location from separate caller assertions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiscoveredDevice {
    identity: PciIdentity,
    location: PciLocation,
}

impl DiscoveredDevice {
    pub const fn new(identity: PciIdentity, location: PciLocation) -> Self {
        Self { identity, location }
    }

    pub const fn identity(&self) -> PciIdentity {
        self.identity
    }

    pub const fn location(&self) -> PciLocation {
        self.location
    }
}

/// Bounded retention of discovered display devices from PCI discovery.
/// Every recorded device is counted; devices beyond the bound are
/// counted but not stored, skipped (non-type-0) functions are counted
/// via [`Self::record_skipped`], and [`Self::is_complete`] reports any
/// such loss so selection reporting can fail closed on an incomplete
/// enumeration instead of silently selecting over a partial list. PCI
/// discovery (`pci.rs`) stores through this type and the host tests
/// exercise the exact production retention logic.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DisplayIdentitySlots<const N: usize> {
    slots: [Option<DiscoveredDevice>; N],
    count: usize,
}

impl<const N: usize> DisplayIdentitySlots<N> {
    pub const fn new() -> Self {
        Self { slots: [None; N], count: 0 }
    }

    /// Record one discovered device. Returns `(index, stored)`: the
    /// zero-based discovery index and whether it was retained. Never
    /// indexes by hostile counts and never drops the count.
    pub fn record(&mut self, device: DiscoveredDevice) -> (usize, bool) {
        let index = self.count;
        self.count += 1;
        let stored = self
            .slots
            .iter_mut()
            .find(|slot| slot.is_none())
            .map(|slot| {
                *slot = Some(device);
                true
            })
            .unwrap_or(false);
        (index, stored)
    }

    /// Count a display-class function whose identity could not be
    /// interpreted (non-type-0 header). Nothing is stored, and the
    /// enumeration is thereafter incomplete by construction.
    pub fn record_skipped(&mut self) {
        self.count += 1;
    }

    pub const fn devices(&self) -> &[Option<DiscoveredDevice>] {
        &self.slots
    }

    /// Total display identities recorded, including unstored overflow.
    pub const fn count(&self) -> usize {
        self.count
    }

    pub const fn stored_count(&self) -> usize {
        let mut stored = 0;
        let mut index = 0;
        while index < N {
            if self.slots[index].is_some() {
                stored += 1;
            }
            index += 1;
        }
        stored
    }

    /// True only when every recorded identity was retained. Note this
    /// proves retention completeness, not discovery completeness: a
    /// function discovery itself missed is invisible here.
    pub const fn is_complete(&self) -> bool {
        self.count == self.stored_count()
    }
}

impl<const N: usize> Default for DisplayIdentitySlots<N> {
    fn default() -> Self {
        Self::new()
    }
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
    #[cfg(test)]
    InvalidInitialization,
    #[cfg(test)]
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

/// Deterministic automatic selection outcome for one exact PCI identity.
/// Selection is registry matching only: it verifies no signature, grants no
/// DMA and never binds a driver. Authorization is the separate gate in
/// [`authorize_selected_driver`], and binding additionally requires
/// [`native_binding_available`] to become true in a future lifecycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DriverSelection {
    /// No eligible trusted entry matches the complete identity tuple
    /// (including a malformed/absent vendor ID). Boot continues on the
    /// firmware framebuffer fallback.
    NoTrustedDriver,
    /// More than one eligible entry matches. Ambiguity always fails closed,
    /// regardless of registry order.
    AmbiguousRegistry,
    /// Exactly one eligible entry matches. Still not authorized to bind.
    Selected {
        driver_id: u32,
        release_sequence: u64,
        abi_version: u16,
    },
}

impl DriverSelection {
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoTrustedDriver => "no_trusted_driver",
            Self::AmbiguousRegistry => "ambiguous_registry",
            Self::Selected { .. } => "selected",
        }
    }
}

/// A registry entry is eligible for selection only when it satisfies the
/// same field rules [`verify_package_integrity`] enforces on the trusted
/// entry: non-zero driver/ABI/signing-key/release fields, a well-formed
/// hardware vendor ID, non-zero image and manifest digests, and a pinned
/// manifest digest equal to the manifest's own digest. An ineligible entry
/// can never be selected merely by matching the hardware tuple, and an
/// ineligible duplicate cannot manufacture ambiguity either.
fn selection_eligible(entry: &TrustedDriver) -> bool {
    entry.manifest.driver_id != 0
        && entry.manifest.abi_version != 0
        && entry.manifest.signing_key_id != 0
        && entry.manifest.release_sequence != 0
        && entry.manifest.hardware.is_well_formed()
        && !entry.manifest.image_sha256.iter().all(|byte| *byte == 0)
        && !entry.manifest.manifest_sha256.iter().all(|byte| *byte == 0)
        && entry.pinned_manifest_sha256 == entry.manifest.manifest_sha256
}

/// Select the trusted driver for one exact PCI identity, deterministically
/// and independent of registry order. Vendor-only or near-miss matches
/// (different subsystem, revision or class fields) never select.
pub fn select_driver(
    registry: &[TrustedDriver],
    hardware: PciIdentity,
) -> DriverSelection {
    if !hardware.is_well_formed() {
        return DriverSelection::NoTrustedDriver;
    }
    let mut matches = registry
        .iter()
        .filter(|entry| selection_eligible(entry) && entry.manifest.hardware == hardware);
    let Some(entry) = matches.next() else {
        return DriverSelection::NoTrustedDriver;
    };
    if matches.next().is_some() {
        return DriverSelection::AmbiguousRegistry;
    }
    DriverSelection::Selected {
        driver_id: entry.manifest.driver_id,
        release_sequence: entry.manifest.release_sequence,
        abi_version: entry.manifest.abi_version,
    }
}

/// The one driver a boot path may proceed with after every authorization
/// gate passes. Fields are private (mirroring [`VerifiedDriverPackage`]):
/// the only constructor is [`authorize_selected_driver`], so kernel code
/// cannot fabricate authorization by struct literal. `DriverSelection`
/// above stays a plain diagnostic report; this token is the gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedDriver {
    driver_id: u32,
    release_sequence: u64,
    abi_version: u16,
}

impl SelectedDriver {
    pub const fn driver_id(self) -> u32 {
        self.driver_id
    }

    pub const fn release_sequence(self) -> u64 {
        self.release_sequence
    }

    pub const fn abi_version(self) -> u16 {
        self.abi_version
    }
}

/// Sealed admission of one authorized driver for one bound device
/// (ADR-0159). Not `Clone` or `Copy`; the only production constructor is
/// [`admit_selected_driver`], which runs every gate of
/// [`authorize_selected_driver`]. The driver supervisor consumes one per
/// load and one per restart, so each epoch re-verifies the package, the
/// release anchor, the resource leases and the DMA proof.
#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct DriverAdmission {
    location: PciLocation,
    selected: SelectedDriver,
    evidence: AuthorizationEvidence,
    /// The DMA domain id the admission's proof bundle was collected for
    /// (ADR-0160).
    dma_domain: u16,
    /// The IOMMU unit that proof found translating the device (ADR-0161).
    dma_unit: u64,
    /// The authenticated release anchor generation the admission was
    /// minted against; the supervisor re-reads the anchor on use
    /// (ADR-0162).
    release_generation: u64,
    /// The exact identity tuple the binding was made for; the supervisor
    /// measures the function against it while the driver runs (ADR-0194).
    hardware: PciIdentity,
}

impl DriverAdmission {
    pub const fn location(&self) -> PciLocation {
        self.location
    }

    pub const fn driver(&self) -> SelectedDriver {
        self.selected
    }

    #[cfg(test)]
    pub(crate) const fn evidence(&self) -> AuthorizationEvidence {
        self.evidence
    }

    /// The domain id whose isolation the DMA proof established; the
    /// supervisor attaches only a domain with this id (ADR-0160).
    #[cfg(test)]
    pub const fn dma_domain(&self) -> u16 {
        self.dma_domain
    }

    /// The unit whose translation the DMA proof covered (ADR-0161).
    #[cfg(test)]
    pub const fn dma_unit(&self) -> u64 {
        self.dma_unit
    }

    /// The release anchor generation this admission was minted against.
    #[cfg(test)]
    pub const fn release_generation(&self) -> u64 {
        self.release_generation
    }

    /// The identity tuple the device was bound with (ADR-0194).
    #[cfg(test)]
    pub const fn hardware(&self) -> PciIdentity {
        self.hardware
    }

    /// Host-test fixture for supervisor tests. Not compiled into the kernel.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(
        location: PciLocation,
        driver_id: u32,
        evidence: AuthorizationEvidence,
        dma_domain: u16,
        dma_unit: u64,
    ) -> Self {
        Self {
            location,
            selected: SelectedDriver { driver_id, release_sequence: 1, abi_version: 1 },
            evidence,
            dma_domain,
            dma_unit,
            release_generation: 1,
            hardware: HOST_TEST_IDENTITY,
        }
    }

    /// Host-test fixture: the same admission bound with another identity.
    #[cfg(test)]
    pub(crate) fn host_test_with_hardware(mut self, hardware: PciIdentity) -> Self {
        self.hardware = hardware;
        self
    }
}

/// The identity host-test admissions carry: what the group-audit fake's
/// default endpoint answers (id dword 0x1234_8086, zero class and
/// subsystem dwords).
#[cfg(test)]
pub(crate) const HOST_TEST_IDENTITY: PciIdentity = PciIdentity::from_config_words(0x1234_8086, 0, 0);

/// A verified package bound to one exact physical device. Fields are
/// private: the only constructor is [`Self::bind`], which requires the
/// package's signed manifest hardware tuple to equal the queried device
/// identity. Authorization ties selection, package, release token, PCI
/// location/BDF and DMA domain proof to this one binding, so evidence
/// produced for one device/package cannot be replayed for another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceBinding {
    hardware: PciIdentity,
    location: PciLocation,
    driver_id: u32,
    release_sequence: u64,
    abi_version: u16,
}

impl DeviceBinding {
    /// Bind a verified package to one discovered device. The identity
    /// and its segment/BDF arrive as one discovery record; the signed
    /// manifest hardware must equal the discovered identity exactly.
    pub fn bind(
        package: &VerifiedDriverPackage<'_>,
        discovered: DiscoveredDevice,
    ) -> Result<Self, DriverError> {
        let hardware = discovered.identity();
        let location = discovered.location();
        if !hardware.is_well_formed()
            || location.device >= 32
            || location.function >= 8
            || package.manifest().hardware != hardware
        {
            return Err(DriverError::NotTrusted);
        }
        Ok(Self {
            hardware,
            location,
            driver_id: package.manifest().driver_id,
            release_sequence: package.manifest().release_sequence,
            abi_version: package.manifest().abi_version,
        })
    }

    #[cfg(test)]
    pub const fn hardware(self) -> PciIdentity {
        self.hardware
    }

    #[cfg(test)]
    pub const fn location(self) -> PciLocation {
        self.location
    }

    #[cfg(test)]
    pub const fn driver_id(self) -> u32 {
        self.driver_id
    }

    #[cfg(test)]
    pub const fn release_sequence(self) -> u64 {
        self.release_sequence
    }
}

/// Authorize the uniquely selected driver for one bound device. Every
/// gate is established from typed evidence, never caller-asserted flags:
/// package integrity and signature verification are inherent in
/// `VerifiedDriverPackage` (its only constructor verified both), the
/// persistent release floor is inherent in `ReleaseAuthorization` (its
/// only constructor checked/advanced the authenticated anchor for this
/// exact package), exclusive resources are proven against live ledger
/// claims owned by the bound location, and DMA isolation requires a
/// [`DmaProofBundle`] collected for this exact location (`None` —
/// detection-only state — never passes; see
/// [`DmaIsolationEvidence::from_detection_facts`]).
/// Authorization is still not binding: production registries are empty
/// and no loader is wired in. Unused by the kernel bin until that
/// lifecycle exists, hence the staged-API dead-code allowance (same
/// pattern as the display catalog).
#[cfg(test)]
pub fn authorize_selected_driver<const N: usize>(
    registry: &[TrustedDriver],
    binding: &DeviceBinding,
    package: &VerifiedDriverPackage<'_>,
    release: &driver_release::ReleaseAuthorization,
    store: &mut impl driver_release::DriverReleaseStore,
    ledger: &ResourceLedger<N>,
    leases: &[ResourceLease],
    dma_proof: Option<&DmaProofBundle>,
) -> Result<SelectedDriver, DriverError> {
    authorize_selected(registry, binding, package, release, store, ledger, leases, dma_proof)
        .map(|(selected, _)| selected)
}

/// Runs every gate of [`authorize_selected_driver`] and returns the
/// sealed admission the driver supervisor needs to load or restart this
/// driver on this device (ADR-0159).
pub(crate) fn admit_selected_driver<const N: usize>(
    registry: &[TrustedDriver],
    binding: &DeviceBinding,
    package: &VerifiedDriverPackage<'_>,
    release: &driver_release::ReleaseAuthorization,
    store: &mut impl driver_release::DriverReleaseStore,
    ledger: &ResourceLedger<N>,
    leases: &[ResourceLease],
    dma_proof: Option<&DmaProofBundle>,
) -> Result<DriverAdmission, DriverError> {
    let (selected, evidence) =
        authorize_selected(registry, binding, package, release, store, ledger, leases, dma_proof)?;
    // authorize_selected refused a missing bundle; this is only the type.
    let Some(bundle) = dma_proof else {
        return Err(DriverError::IsolationUnavailable);
    };
    Ok(DriverAdmission {
        location: binding.location,
        selected,
        evidence,
        dma_domain: bundle.domain(),
        dma_unit: bundle.unit_base(),
        release_generation: release.generation(),
        hardware: binding.hardware,
    })
}

fn authorize_selected<const N: usize>(
    registry: &[TrustedDriver],
    binding: &DeviceBinding,
    package: &VerifiedDriverPackage<'_>,
    release: &driver_release::ReleaseAuthorization,
    store: &mut impl driver_release::DriverReleaseStore,
    ledger: &ResourceLedger<N>,
    leases: &[ResourceLease],
    dma_proof: Option<&DmaProofBundle>,
) -> Result<(SelectedDriver, AuthorizationEvidence), DriverError> {
    let selected = match select_driver(registry, binding.hardware) {
        DriverSelection::Selected {
            driver_id,
            release_sequence,
            abi_version,
        } => SelectedDriver { driver_id, release_sequence, abi_version },
        DriverSelection::NoTrustedDriver | DriverSelection::AmbiguousRegistry => {
            return Err(DriverError::NotTrusted);
        }
    };
    let manifest = package.manifest();
    // The registry entry itself must be the package's manifest in full
    // (digests and signing key included), not merely a triple collision
    // with some other trusted entry for the same hardware.
    let entry = find_trusted_driver(registry, binding.hardware)?;
    if selected.driver_id != binding.driver_id
        || selected.release_sequence != binding.release_sequence
        || selected.abi_version != binding.abi_version
        || entry.manifest != *manifest
        || manifest.driver_id != binding.driver_id
        || manifest.release_sequence != binding.release_sequence
        || manifest.abi_version != binding.abi_version
        || manifest.hardware != binding.hardware
        || !release.matches(manifest)
    {
        return Err(DriverError::NotTrusted);
    }
    // Freshness: the authenticated anchor must still be at the
    // generation this token was minted for. A retained token for a
    // superseded release (floor advanced since minting) is refused
    // even though it still matches its own package.
    let anchor = store.read_anchor(binding.driver_id)?;
    if anchor.generation != release.generation() {
        return Err(DriverError::RollbackUnverified);
    }
    if leases.is_empty()
        || leases
            .iter()
            .any(|lease| !ledger.owns(*lease) || lease.owner() != binding.location)
    {
        return Err(DriverError::ResourceConflict);
    }
    // DMA evidence must have been produced for this exact location;
    // detection-only state carries no proof bundle and never passes.
    // The bundle's domain must additionally be backed by a live
    // DmaDomain lease for the bound segment owned by the bound
    // location, from the same ledger instance and at the same lease
    // generation the bundle captured — so a bundle minted for one
    // domain, one ledger, or a since-replaced attachment cannot
    // authorize a device attached to (or detached from) another, and
    // stale bundles die when the domain is re-claimed.
    let Some(bundle) = dma_proof else {
        return Err(DriverError::IsolationUnavailable);
    };
    let dma = bound_dma_evidence(bundle, binding.location, ledger, leases)?;
    let evidence = AuthorizationEvidence {
        exact_registry_match: true,
        manifest_integrity_verified: true,
        manifest_signature_verified: true,
        release_sequence_verified: true,
        exclusive_resources_owned: true,
        dma,
    };
    authorize_native_driver(evidence)?;
    Ok((selected, evidence))
}

/// The one check that a DMA proof bundle speaks for `location` on this
/// ledger right now: collected for that function, on this ledger
/// instance, for a domain the function still holds at the lease
/// generation the bundle captured, and complete. The authorization gate
/// calls it, and the staged admission front end calls it before the
/// irreversible release step so an unbound proof never moves the floor.
fn bound_dma_evidence<const N: usize>(
    bundle: &DmaProofBundle,
    location: PciLocation,
    ledger: &ResourceLedger<N>,
    leases: &[ResourceLease],
) -> Result<DmaIsolationEvidence, DriverError> {
    if bundle.location() != location
        || bundle.ledger_id() != ledger.id
        || !leases.iter().any(|lease| {
            lease.owner() == location
                && lease.generation() == bundle.domain_generation()
                && ledger.owns_domain(*lease, location.segment, bundle.domain())
        })
    {
        return Err(DriverError::IsolationUnavailable);
    }
    let Some(dma) = DmaIsolationEvidence::from_validated_runtime(bundle) else {
        return Err(DriverError::IsolationUnavailable);
    };
    if !dma.permits_dma_for(location) {
        return Err(DriverError::IsolationUnavailable);
    }
    Ok(dma)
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
/// Production verifies through the admission pipeline's registries
/// (`verify_driver_package_with_registries`); this entry is for the tests.
#[cfg(test)]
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
/// The admission pipeline calls the registry form directly; this entry,
/// over the production registries, is exercised by the tests.
#[cfg(test)]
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
    /// The one PCI function these properties were measured for. Evidence
    /// is never transferable: a gate admits a function only with evidence
    /// measured for that exact function (ADR-0203).
    subject: Option<PciLocation>,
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
            subject: None,
        }
    }

    /// Every property holds for the function the evidence names. Evidence
    /// naming no function never permits DMA.
    pub const fn permits_dma(self) -> bool {
        self.remapping_table_valid
            && self.iommu_unit_enabled
            && self.interrupt_remapping_enabled
            && self.device_group_isolated
            && self.device_domain_attached
            && self.mappings_validated
            && self.subject.is_some()
    }

    /// The function this evidence was measured for, if any.
    #[cfg(test)]
    pub const fn measured_for(self) -> Option<PciLocation> {
        self.subject
    }

    /// [`Self::permits_dma`], and measured for exactly `location`. Both
    /// admission paths use this check, so neither can admit one function
    /// on another function's evidence.
    pub const fn permits_dma_for(self, location: PciLocation) -> bool {
        self.permits_dma()
            && match self.subject {
                Some(subject) => {
                    subject.segment == location.segment
                        && subject.bus == location.bus
                        && subject.device == location.device
                        && subject.function == location.function
                }
                None => false,
            }
    }

    /// Evidence generated from actual IOMMU detection runtime state.
    /// Boot detection (see `iommu_detect`) only probes register windows
    /// read-only: it validates no remapping table, enables no unit and
    /// no interrupt remapping, proves no isolation group, attaches no
    /// domain and validates no mapping. Firmware-enabled units are
    /// firmware state, not OS enablement, and never count here. This
    /// producer therefore always yields denying evidence today; the
    /// report names the first missing gate so boot logs show exactly
    /// how far runtime state got. Production DMA stays disabled until
    /// a stage produces a [`DmaProofBundle`] from real runtime actions.
    pub const fn from_detection_facts(facts: &DmaRuntimeFacts) -> DmaEvidenceReport {
        let first_missing_gate = if !facts.detection_ready {
            "detection_not_ready"
        } else if !facts.units_match() {
            "units_incomplete"
        } else {
            "remapping_table_not_validated"
        };
        DmaEvidenceReport {
            evidence: Self::denies_all(),
            detection_ready: facts.detection_ready,
            first_missing_gate,
        }
    }

    /// Evidence from a validated runtime proof bundle: every gate was
    /// produced by counting actual runtime actions (tables examined,
    /// units enabled by this OS, domains attached, mappings validated)
    /// for one bound PCI location. Counts are re-validated here as
    /// defense in depth; `None` if any pair is incomplete. See
    /// [`DmaProofBundle::collect`] for the producer contract and its
    /// current no-production-caller limitation.
    ///
    /// This conversion checks only the bundle's immutable counts —
    /// location, ledger instance and live-domain re-verification
    /// happen in `authorize_selected_driver`, the only sanctioned
    /// gate. That is not a bypass: permitting evidence must be
    /// wrapped in an `AuthorizationEvidence`, whose fields are
    /// private with no constructor, so no code outside this module
    /// can feed `authorize_native_driver` a permitting value.
    pub const fn from_validated_runtime(bundle: &DmaProofBundle) -> Option<Self> {
        if !bundle.counts_complete() {
            return None;
        }
        Some(Self {
            remapping_table_valid: true,
            iommu_unit_enabled: true,
            interrupt_remapping_enabled: true,
            device_group_isolated: true,
            device_domain_attached: true,
            mappings_validated: true,
            subject: Some(bundle.location()),
        })
    }

    // Reported by the boot DMA isolation map (ADR-0319) and the VT-d
    // proofs; the binding gate uses permits_dma.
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

/// Plain runtime facts copied from IOMMU detection counters. A fact
/// struct is data, not proof: `from_detection_facts` is the only
/// producer that consumes it, and it never permits DMA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaRuntimeFacts {
    pub detection_ready: bool,
    pub units_declared: usize,
    pub units_verified: usize,
    pub units_rejected: usize,
    pub firmware_enabled_units: usize,
}

impl DmaRuntimeFacts {
    pub const fn units_match(&self) -> bool {
        self.units_declared > 0
            && self.units_verified == self.units_declared
            && self.units_rejected == 0
    }
}

/// Outcome of generating DMA evidence from detection facts: the
/// (currently always denying) evidence, whether detection itself was
/// ready, and the first missing gate in authorization order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaEvidenceReport {
    pub evidence: DmaIsolationEvidence,
    pub detection_ready: bool,
    pub first_missing_gate: &'static str,
}

/// Sealed construction of DMA proof bundles.
///
/// `DmaProofBundle` values are minted only inside this subtree: the
/// module itself is private to `driver_security`, only the bundle
/// type is re-exported `pub(crate)` for inspection, and its per-gate
/// proof tokens and `collect` are `pub(super)`-visible, so code
/// outside `driver_security` (the future loader, PCI/IOMMU
/// detection callers) cannot fabricate counts that merely look valid.
/// In a kernel build each gate token is minted only from sealed
/// evidence (ADR-0134): units and interrupt remapping from their
/// runtime tokens, the group gate from a passed `audit_group`, tables
/// and mappings from the validator's readback audits (ADR-0135). The
/// count-based `validate` constructors exist only for host tests.
/// There is deliberately no production caller of the validator yet,
/// so production DMA evidence remains denied. The bundle's
/// domain, segment, ledger instance and lease generation are not
/// caller-chosen at all: they are derived at collect time from a live
/// ledger DmaDomain claim, and authorization re-verifies them live.
mod dma_proof {
    #[cfg(test)]
    use super::{DriverError, ResourceLedger, ResourceLease};
    use super::PciLocation;
    #[cfg(test)]
    use super::dma_validator::{MappingAudit, TableAudit};
    #[cfg(test)]
    use super::group_audit::AuditedGroup;
    #[cfg(test)]
    use super::iommu_backend::{OsEnabledUnits, OsRemappedInterrupts};

    const fn complete(done: u32, required: u32) -> bool {
        done == required && required > 0
    }

    macro_rules! gate_token {
        ($name:ident, $done:ident, $doc:expr) => {
            #[doc = $doc]
            #[derive(Clone, Copy, Debug, Eq, PartialEq)]
            pub(super) struct $name {
                $done: u32,
                required: u32,
            }
            impl $name {
                /// Host-test fixtures only: mint from bare counts.
                /// Kernel code mints through the sealed producers
                /// below, never from counts it argues for (ADR-0134).
                #[cfg(test)]
                pub(super) const fn validate(
                    done: u32,
                    required: u32,
                ) -> Result<Self, DriverError> {
                    Self::mint(done, required)
                }
                /// Refuses partial or zero coverage.
                #[cfg(test)]
                const fn mint(done: u32, required: u32) -> Result<Self, DriverError> {
                    if !complete(done, required) {
                        return Err(DriverError::IsolationUnavailable);
                    }
                    Ok(Self { $done: done, required })
                }
                const fn is_complete(&self) -> bool {
                    complete(self.$done, self.required)
                }
            }
        };
    }

    gate_token!(
        TablesValidated,
        examined,
        "Remapping/root tables were examined against hardware state."
    );
    gate_token!(
        UnitEnableProof,
        enabled,
        "IOMMU units were enabled by this OS (firmware state never counts)."
    );
    gate_token!(
        InterruptRemapProof,
        enabled,
        "Interrupt remapping was enabled on every required unit."
    );
    gate_token!(
        MappingsValidated,
        validated,
        "Every required DMA mapping was validated in the tables."
    );

    impl TablesValidated {
        /// Mint only from the table-structure audit `dma_validator`
        /// builds after its readbacks pass (ADR-0135).
        #[cfg(test)]
        pub(super) const fn from_audit(audit: &TableAudit) -> Result<Self, DriverError> {
            Self::mint(audit.structures(), audit.structures())
        }
    }

    impl MappingsValidated {
        /// Mint only from the leaf-by-leaf mapping audit
        /// `dma_validator` builds (ADR-0135).
        #[cfg(test)]
        pub(super) const fn from_audit(audit: &MappingAudit) -> Result<Self, DriverError> {
            Self::mint(audit.mappings(), audit.mappings())
        }
    }

    impl UnitEnableProof {
        /// Mint only from the sealed result of the OS unit-enable
        /// producer, while it is still in force.
        #[cfg(test)]
        pub(super) fn from_units(units: &OsEnabledUnits) -> Result<Self, DriverError> {
            if !units.is_current() {
                return Err(DriverError::IsolationUnavailable);
            }
            Self::mint(units.enabled(), units.declared())
        }
    }

    impl InterruptRemapProof {
        /// Mint only from sealed interrupt-remapping evidence, while
        /// it is still in force.
        #[cfg(test)]
        pub(super) fn from_remap(remap: &OsRemappedInterrupts) -> Result<Self, DriverError> {
            if !remap.is_current() {
                return Err(DriverError::IsolationUnavailable);
            }
            Self::mint(remap.remapped(), remap.declared())
        }
    }

    /// Isolation-group proof bound to one segment and the one IOMMU unit
    /// that translates the group (ADR-0161): every device in the group
    /// was checked to be isolated behind that unit.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) struct GroupIsolationProof {
        segment: u16,
        register_base: u64,
        isolated: u32,
        checked: u32,
    }

    impl GroupIsolationProof {
        /// Mint only from a passed group audit: the segment and the
        /// member count come from the audit, not from the caller.
        #[cfg(test)]
        pub(super) const fn from_audit(audit: &AuditedGroup) -> Result<Self, DriverError> {
            Self::mint(audit.segment(), audit.register_base(), audit.members(), audit.members())
        }

        /// Host-test fixtures only (ADR-0134).
        #[cfg(test)]
        pub(super) const fn validate(
            segment: u16,
            register_base: u64,
            isolated: u32,
            checked: u32,
        ) -> Result<Self, DriverError> {
            Self::mint(segment, register_base, isolated, checked)
        }

        #[cfg(test)]
        const fn mint(
            segment: u16,
            register_base: u64,
            isolated: u32,
            checked: u32,
        ) -> Result<Self, DriverError> {
            if register_base == 0 || !complete(isolated, checked) {
                return Err(DriverError::IsolationUnavailable);
            }
            Ok(Self { segment, register_base, isolated, checked })
        }

        const fn is_complete(&self) -> bool {
            complete(self.isolated, self.checked)
        }
    }

    /// Proof bundle for one bound device: gate tokens plus the domain
    /// attachment derived from a live ledger claim (location = lease
    /// owner, segment/domain from the claim, ledger instance and lease
    /// generation captured for stale/replay rejection at authorize
    /// time). Fields are private; `collect` is the only constructor.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct DmaProofBundle {
        location: PciLocation,
        domain: u16,
        ledger_id: u64,
        domain_generation: u64,
        tables: TablesValidated,
        units: UnitEnableProof,
        int_remap: InterruptRemapProof,
        group: GroupIsolationProof,
        mappings: MappingsValidated,
    }

    impl DmaProofBundle {
        /// Collect a bundle from validated gate tokens plus a live
        /// DmaDomain lease. The ledger is the authority for the
        /// domain: segment/domain, ledger instance and generation are
        /// read back from the claim, never supplied by the caller.
        /// Visible only within the `driver_security` subtree (the
        /// future hardware-validator home); no production caller
        /// exists yet, which is exactly why DMA stays denied.
        #[cfg(test)]
        pub(super) fn collect<const N: usize>(
            ledger: &ResourceLedger<N>,
            domain_lease: ResourceLease,
            tables: TablesValidated,
            units: UnitEnableProof,
            int_remap: InterruptRemapProof,
            group: GroupIsolationProof,
            mappings: MappingsValidated,
        ) -> Result<Self, DriverError> {
            let Some((segment, domain)) = ledger.domain_of(domain_lease) else {
                return Err(DriverError::IsolationUnavailable);
            };
            let location = domain_lease.owner();
            if location.segment != segment
                || location.device >= 32
                || location.function >= 8
                || group.segment != segment
                || !tables.is_complete()
                || !units.is_complete()
                || !int_remap.is_complete()
                || !group.is_complete()
                || !mappings.is_complete()
            {
                return Err(DriverError::IsolationUnavailable);
            }
            Ok(Self {
                location,
                domain,
                ledger_id: domain_lease.ledger_id(),
                domain_generation: domain_lease.generation(),
                tables,
                units,
                int_remap,
                group,
                mappings,
            })
        }

        /// Defense-in-depth re-validation of every gate token.
        pub const fn counts_complete(&self) -> bool {
            self.tables.is_complete()
                && self.units.is_complete()
                && self.int_remap.is_complete()
                && self.group.is_complete()
                && self.mappings.is_complete()
        }

        pub const fn location(&self) -> PciLocation {
            self.location
        }

        pub const fn domain(&self) -> u16 {
            self.domain
        }

        /// The unit that translates the bound device's isolation group.
        pub const fn unit_base(&self) -> u64 {
            self.group.register_base
        }

        pub const fn ledger_id(&self) -> u64 {
            self.ledger_id
        }

        pub const fn domain_generation(&self) -> u64 {
            self.domain_generation
        }
    }
}

pub(crate) use dma_proof::DmaProofBundle;

/// In-subtree DMA validator: mints proof bundles from audit
/// readbacks over live translation tables. Staged API — no
/// production caller exists yet, so DMA stays denied, and only the host
/// tests build it (ADR-0327).
#[cfg(test)]
#[path = "driver_security/dma_validator.rs"]
mod dma_validator;

/// Measured isolation-group audit feeding `dma_validator`
/// (ADR-0120). Staged with it: no production caller, DMA denied.
#[path = "driver_security/group_audit.rs"]
mod group_audit;
#[cfg(not(test))]
pub(crate) use group_audit::{FirmwareGroupRef, ReadinessTally, audit_led_group};
/// Supervisor readback of a driver's configured registers through the
/// function's own memory BAR (ADR-0192). No production caller: no
/// driver loads without keys and DMA isolation evidence.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[path = "driver_security/register_readback.rs"]
mod register_readback;
#[cfg(feature = "qemu-iommu-smoke")]
pub(crate) use register_readback::qemu_edu_readback;
#[cfg(feature = "qemu-iommu-smoke")]
pub(crate) use register_readback::MmioRead32;
/// Measured presence of a driver's PCI function (ADR-0194). No production
/// caller: no driver loads without keys and DMA isolation evidence.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[path = "driver_security/function_presence.rs"]
mod function_presence;
#[cfg(feature = "qemu-iommu-smoke")]
pub(crate) use function_presence::{qemu_edu_presence, FunctionPresence};

/// PCIe capability walk and ACS path policy (ADR-0126). Pure and
/// read-only; no production caller and no ECAM reader yet, so the
/// group audit still refuses every device behind a bridge.
#[path = "driver_security/pcie_acs.rs"]
pub(crate) mod pcie_acs;

/// Native PCI Express slot service (ADR-0302): attention-button
/// requests, slot power and removal proof under a committed `_OSC`.
/// Only the hot-plug proof services slots; the default boot leaves every
/// slot as firmware left it.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
#[path = "driver_security/pcie_hotplug.rs"]
pub(crate) mod pcie_hotplug;

/// Address space for a function firmware never configured (ADR-0311):
/// BAR sizing, bridge windows and placement. Pure. The boot report
/// decodes bridge windows; only the hot-plug proof assigns address space.
#[path = "driver_security/pci_resources.rs"]
pub(crate) mod pci_resources;

/// The boot DMA isolation map's classification of each PCI function
/// (ADR-0319). Pure and read-only.
#[path = "driver_security/isolation_map.rs"]
pub(crate) mod isolation_map;

/// One function's capabilities, link and error status. Read-only
/// (ADR-0318).
#[path = "driver_security/pci_capabilities.rs"]
pub(crate) mod pci_capabilities;

/// Read-only conventional PCI inventory for nonzero MCFG segments.
#[path = "driver_security/pci_segment_inventory.rs"]
pub(crate) mod pci_segment_inventory;

/// The kernel's read-only configuration reader and the boot report of
/// each bridged endpoint's path (ADR-0132). Diagnostics only.
#[cfg(not(test))]
#[path = "driver_security/kernel_pci_config.rs"]
pub(crate) mod kernel_pci_config;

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
    #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
    Memory { base: u64, length: u64 },
    #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
    IoPort { base: u16, length: u16 },
    #[cfg(test)]
    Interrupt { vector: u8 },
    DmaDomain { segment: u16, domain: u16 },
    /// The owner holds this other PCI function of its isolation
    /// group quiesced (bus mastering off) for as long as the owner
    /// keeps its DMA domain (ADR-0121). While the claim is live no
    /// claim may be made *by* that function, and the claim cannot be
    /// released while its owner still holds a `DmaDomain` claim, so
    /// a group peer cannot be handed to another driver under a live
    /// DMA proof bundle.
    QuiescedFunction { segment: u16, bus: u8, device: u8, function: u8 },
}

impl HardwareResource {
    fn validate(self) -> Result<(), DriverError> {
        match self {
            #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
            Self::Memory { base, length } => {
                if base == 0 || length == 0 || base.checked_add(length).is_none() {
                    return Err(DriverError::InvalidResource);
                }
            }
            #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
            Self::IoPort { base, length } => {
                if base == 0
                    || length == 0
                    || u32::from(base) + u32::from(length) > 0x1_0000
                {
                    return Err(DriverError::InvalidResource);
                }
            }
            #[cfg(test)]
            Self::Interrupt { vector } if !(0x20..=0xfe).contains(&vector) => {
                return Err(DriverError::InvalidResource);
            }
            Self::QuiescedFunction { device, function, .. } if device >= 32 || function >= 8 => {
                return Err(DriverError::InvalidResource);
            }
            #[cfg(test)]
            Self::Interrupt { .. } => {}
            Self::DmaDomain { .. } | Self::QuiescedFunction { .. } => {}
        }
        Ok(())
    }

    fn conflicts(self, other: Self) -> bool {
        match (self, other) {
            #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
            (
                Self::Memory { base: a, length: al },
                Self::Memory { base: b, length: bl },
            ) => a < b.saturating_add(bl) && b < a.saturating_add(al),
            #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
            (
                Self::IoPort { base: a, length: al },
                Self::IoPort { base: b, length: bl },
            ) => {
                u32::from(a) < u32::from(b) + u32::from(bl)
                    && u32::from(b) < u32::from(a) + u32::from(al)
            }
            #[cfg(test)]
            (Self::Interrupt { vector: a }, Self::Interrupt { vector: b }) => a == b,
            (
                Self::DmaDomain { segment: a, domain: ad },
                Self::DmaDomain { segment: b, domain: bd },
            ) => a == b && ad == bd,
            (Self::QuiescedFunction { .. }, Self::QuiescedFunction { .. }) => self == other,
            _ => false,
        }
    }
}

/// Why a function below a slot is not free to lose power (ADR-0310).
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotHolder {
    /// This function holds a live claim of its own.
    Owner(PciLocation),
    /// `owner` holds this function quiesced as a group peer.
    QuiescedPeer { owner: PciLocation, peer: PciLocation },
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
    ledger_id: u64,
}

impl ResourceLease {
    pub const fn owner(&self) -> PciLocation {
        self.owner
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub const fn ledger_id(&self) -> u64 {
        self.ledger_id
    }
}

/// Fixed-capacity ownership ledger. The caller must serialize access; the
/// kernel boot path is currently single-CPU while PCI ownership is planned.
/// Every ledger instance carries a unique ID stamped into its leases, so
/// a lease minted by one ledger can never satisfy ownership checks
/// against another ledger that merely holds an identically-shaped claim.
pub struct ResourceLedger<const N: usize> {
    claims: [Option<ResourceClaim>; N],
    next_generation: u64,
    id: u64,
}

// Relaxed is sufficient: only uniqueness of ledger IDs matters, no
// happens-before synchronization is derived from the counter.
static NEXT_LEDGER_ID: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(1);

impl<const N: usize> ResourceLedger<N> {
    pub fn new() -> Self {
        let id = NEXT_LEDGER_ID
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        Self { claims: [None; N], next_generation: 1, id }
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
        if let HardwareResource::QuiescedFunction { segment, bus, device, function } = resource {
            let peer = PciLocation { segment, bus, device, function };
            if segment != owner.segment || peer == owner {
                return Err(DriverError::InvalidResource);
            }
            // A function some driver already claims resources for is
            // not quiesced on this owner's behalf.
            if self.claims.iter().flatten().any(|claim| claim.owner == peer) {
                return Err(DriverError::ResourceConflict);
            }
        }
        // No claims by a function another owner holds quiesced.
        if self.claims.iter().flatten().any(|claim| {
            claim.resource == HardwareResource::QuiescedFunction {
                segment: owner.segment,
                bus: owner.bus,
                device: owner.device,
                function: owner.function,
            }
        }) {
            return Err(DriverError::ResourceConflict);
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
        Ok(ResourceLease { slot, owner, generation, ledger_id: self.id })
    }

    pub fn release(&mut self, lease: ResourceLease) -> Result<(), DriverError> {
        let Some(Some(claim)) = self.claims.get(lease.slot) else {
            return Err(DriverError::StaleLease);
        };
        if lease.ledger_id != self.id
            || claim.owner != lease.owner
            || claim.generation != lease.generation
        {
            return Err(DriverError::StaleLease);
        }
        // Group peers stay held while the owner keeps a DMA domain:
        // release the domain first (which stales every bundle bound
        // to it), then the peers.
        if matches!(claim.resource, HardwareResource::QuiescedFunction { .. })
            && self.claims.iter().flatten().any(|other| {
                other.owner == claim.owner
                    && matches!(other.resource, HardwareResource::DmaDomain { .. })
            })
        {
            return Err(DriverError::ResourceConflict);
        }
        self.claims[lease.slot] = None;
        Ok(())
    }

    /// True while any live claim in this ledger belongs to `owner`.
    #[cfg(test)]
    pub(crate) fn holds_any(&self, owner: PciLocation) -> bool {
        self.claims.iter().flatten().any(|claim| claim.owner == owner)
    }

    /// Every live address-space claim: `(base, length)` of each memory
    /// range, and of each I/O range with `io` true (ADR-0320).
    #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
    pub(crate) fn address_ranges(&self) -> impl Iterator<Item = (u64, u64, bool)> + '_ {
        self.claims.iter().flatten().filter_map(|claim| match claim.resource {
            HardwareResource::Memory { base, length } => Some((base, length, false)),
            HardwareResource::IoPort { base, length } => Some((u64::from(base), u64::from(length), true)),
            _ => None,
        })
    }

    /// The first live claim that ties a function on `segment` with a
    /// bus in `first_bus..=last_bus` to a driver (ADR-0310): a claim that
    /// function makes, or a `QuiescedFunction` claim another owner holds
    /// for it. `None` only when no live claim touches the range. The
    /// native slot service powers a slot off only on `None` for every bus
    /// below it.
    #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
    pub(crate) fn holder_below(&self, segment: u16, first_bus: u8, last_bus: u8) -> Option<SlotHolder> {
        let below = |location: PciLocation| {
            location.segment == segment && (first_bus..=last_bus).contains(&location.bus)
        };
        self.claims.iter().flatten().find_map(|claim| {
            if below(claim.owner) {
                return Some(SlotHolder::Owner(claim.owner));
            }
            match claim.resource {
                HardwareResource::QuiescedFunction { segment, bus, device, function } => {
                    let peer = PciLocation { segment, bus, device, function };
                    below(peer).then_some(SlotHolder::QuiescedPeer { owner: claim.owner, peer })
                }
                _ => None,
            }
        })
    }

    /// True while `owner` holds a live `QuiescedFunction` claim for
    /// `peer` in this ledger.
    #[cfg(test)]
    pub(crate) fn holds_quiesced(&self, owner: PciLocation, peer: PciLocation) -> bool {
        self.claims.iter().flatten().any(|claim| {
            claim.owner == owner
                && claim.resource
                    == HardwareResource::QuiescedFunction {
                        segment: peer.segment,
                        bus: peer.bus,
                        device: peer.device,
                        function: peer.function,
                    }
        })
    }

    /// True only while this exact lease (ledger instance, slot, owner,
    /// generation) is a live claim here. A released, superseded, or
    /// foreign-ledger lease copy never satisfies ownership, even though
    /// leases are `Copy`.
    pub fn owns(&self, lease: ResourceLease) -> bool {
        lease.ledger_id == self.id
            && matches!(
                self.claims.get(lease.slot),
                Some(Some(claim))
                    if claim.owner == lease.owner
                        && claim.generation == lease.generation
            )
    }

    /// The `(base, length)` this live lease actually claims, read back
    /// from the ledger claim itself. `None` for stale, foreign or
    /// non-memory leases. The register readback (ADR-0192) bounds its
    /// reads by this, never by a caller-supplied range.
    #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
    pub(crate) fn memory_of(&self, lease: ResourceLease) -> Option<(u64, u64)> {
        if lease.ledger_id != self.id {
            return None;
        }
        match self.claims.get(lease.slot) {
            Some(Some(claim)) if claim.owner == lease.owner && claim.generation == lease.generation => {
                match claim.resource {
                    HardwareResource::Memory { base, length } => Some((base, length)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The `(segment, domain)` this live lease actually claims, read
    /// back from the ledger claim itself. `None` for stale, foreign or
    /// non-domain leases. This is how a DMA proof bundle derives its
    /// domain instead of trusting a caller-supplied number.
    pub(crate) fn domain_of(&self, lease: ResourceLease) -> Option<(u16, u16)> {
        if lease.ledger_id != self.id {
            return None;
        }
        match self.claims.get(lease.slot) {
            Some(Some(claim))
                if claim.owner == lease.owner
                    && claim.generation == lease.generation =>
            {
                match claim.resource {
                    HardwareResource::DmaDomain { segment, domain } => {
                        Some((segment, domain))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// This ledger's unique id, the one stamped into its leases.
    #[cfg(test)]
    pub(crate) const fn id(&self) -> u64 {
        self.id
    }

    /// The interrupt vector this live lease actually claims, read back
    /// from the ledger claim itself. `None` for stale, foreign or
    /// non-interrupt leases (ADR-0187).
    #[cfg(test)]
    pub(crate) fn vector_of(&self, lease: ResourceLease) -> Option<u8> {
        if lease.ledger_id != self.id {
            return None;
        }
        match self.claims.get(lease.slot) {
            Some(Some(claim)) if claim.owner == lease.owner && claim.generation == lease.generation => {
                match claim.resource {
                    HardwareResource::Interrupt { vector } => Some(vector),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// True only while this live lease claims exactly the DMA domain
    /// `HardwareResource::DmaDomain { segment, domain }`. Binds a DMA
    /// proof bundle's domain to a real ledger-backed attachment.
    pub fn owns_domain(&self, lease: ResourceLease, segment: u16, domain: u16) -> bool {
        lease.ledger_id == self.id
            && matches!(
            self.claims.get(lease.slot),
            Some(Some(claim))
                if claim.owner == lease.owner
                    && claim.generation == lease.generation
                    && claim.resource
                        == HardwareResource::DmaDomain { segment, domain }
        )
    }
}

impl<const N: usize> Default for ResourceLedger<N> {
    fn default() -> Self { Self::new() }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum InitStep {
    #[cfg(test)]
    InterruptsMasked,
    #[cfg(test)]
    DeviceQuiesced,
    #[cfg(test)]
    RegistersConfigured,
    #[cfg(test)]
    InterruptHandlerInstalled,
    #[cfg(test)]
    DmaDomainAttached,
    #[cfg(test)]
    BusMasterEnabled,
}

/// Transaction journal for future native drivers. Hardware actions must only
/// be recorded after successful application; rollback is returned in strict
/// reverse order and does not itself claim hardware cleanup succeeded.
#[cfg(test)]
pub struct DriverInitTransaction {
    applied: [Option<InitStep>; MAX_INIT_STEPS],
    length: usize,
    authorized: bool,
}

#[cfg(test)]
pub struct RollbackPlan {
    actions: [Option<InitStep>; MAX_INIT_STEPS],
    length: usize,
    completed: usize,
}

#[cfg(test)]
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

#[cfg(test)]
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
/// Superseded in the admission path by the release store
/// (`driver_release`); kept for its host tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RollbackLedger {
    /// Entries are append-only and ordered from oldest to newest.
    entries: [u64; 8],
    /// Count of valid entries (0 = empty, 8 = full).
    count: u8,
}

#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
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
            subject: Some(PciLocation { segment: 0, bus: 0, device: 2, function: 0 }),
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
            subject: Some(PciLocation { segment: 0, bus: 0, device: 2, function: 0 }),
        }
    }

    #[test]
    fn config_words_decode_the_complete_selection_tuple() {
        // 8086:1912-class fixture words: id, revision/class, subsystem.
        let identity = PciIdentity::from_config_words(
            0x1912_8086,
            0x0300_8002,
            0x0011_1043,
        );
        assert_eq!(identity, PciIdentity {
            vendor_id: 0x8086,
            device_id: 0x1912,
            subsystem_vendor_id: 0x1043,
            subsystem_device_id: 0x0011,
            revision: 0x02,
            class: 0x03,
            subclass: 0x00,
            programming_interface: 0x80,
        });
        assert!(identity.is_well_formed());
        for vendor in [0, u16::MAX] {
            let absent = PciIdentity { vendor_id: vendor, ..identity };
            assert!(!absent.is_well_formed());
        }
        // Header-type byte is config 0x0E (bits 16-23 of dword 0x0C);
        // the multifunction bit (0x80) is masked off.
        assert_eq!(pci_header_type(0x0000_0000), 0);
        assert_eq!(pci_header_type(0x0080_0000), 0);
        assert_eq!(pci_header_type(0x0001_0000), 1);
        assert_eq!(pci_header_type(0x0082_0000), 2);
        assert_eq!(pci_header_type(0x007f_ffff), 0x7f);
    }

    #[test]
    fn selection_requires_unique_complete_tuple_for_each_vendor_family() {
        // Test fixtures only: exact tuples standing in for one Intel, one
        // AMD and one NVIDIA display device. Selection reads no vendor
        // support claim from these values; the production registry stays
        // empty and these entries exist only inside this test.
        let mut fixtures = Vec::new();
        for vendor_id in [0x8086, 0x1002, 0x10de] {
            let mut manifest = DriverManifest {
                driver_id: vendor_id as u32,
                abi_version: 1,
                signing_key_id: 1,
                release_sequence: 1,
                hardware: PciIdentity { vendor_id, ..DEVICE },
                image_sha256: sha256(IMAGE_BYTES),
                manifest_sha256: [0; SHA256_BYTES],
            };
            manifest.manifest_sha256 = sha256(&manifest.canonical_bytes());
            fixtures.push(TrustedDriver {
                manifest,
                pinned_manifest_sha256: manifest.manifest_sha256,
            });
        }
        for entry in &fixtures {
            let hardware = entry.manifest.hardware;
            let expected = DriverSelection::Selected {
                driver_id: entry.manifest.driver_id,
                release_sequence: 1,
                abi_version: 1,
            };
            assert_eq!(select_driver(&fixtures, hardware), expected);
            assert_eq!(expected.label(), "selected");
            // Registry order must never change the outcome.
            let reversed: Vec<_> = fixtures.iter().rev().copied().collect();
            assert_eq!(select_driver(&reversed, hardware), expected);
            // Any single-field difference is a different device: all
            // eight tuple fields are varied here.
            for changed in [
                PciIdentity { vendor_id: hardware.vendor_id ^ 1, ..hardware },
                PciIdentity { subsystem_vendor_id: 0x9999, ..hardware },
                PciIdentity { subsystem_device_id: 0x9999, ..hardware },
                PciIdentity { revision: hardware.revision ^ 1, ..hardware },
                PciIdentity { device_id: hardware.device_id ^ 1, ..hardware },
                PciIdentity { class: hardware.class ^ 1, ..hardware },
                PciIdentity { subclass: hardware.subclass ^ 1, ..hardware },
                PciIdentity {
                    programming_interface: hardware.programming_interface ^ 1,
                    ..hardware
                },
            ] {
                assert_eq!(select_driver(&fixtures, changed), DriverSelection::NoTrustedDriver);
            }
        }
        assert_eq!(
            DriverSelection::NoTrustedDriver.label(),
            "no_trusted_driver",
        );
        assert_eq!(
            select_driver(&fixtures, PciIdentity { vendor_id: 0xffff, ..DEVICE }),
            DriverSelection::NoTrustedDriver,
        );
        assert_eq!(select_driver(&[], DEVICE), DriverSelection::NoTrustedDriver);
        // Non-vacuous malformed-vendor proof: an otherwise fully eligible
        // entry whose hardware tuple itself carries the malformed vendor
        // must still never select (query gate and eligibility gate agree).
        for vendor_id in [0, u16::MAX] {
            let mut manifest = DriverManifest {
                driver_id: 9,
                abi_version: 1,
                signing_key_id: 1,
                release_sequence: 1,
                hardware: PciIdentity { vendor_id, ..DEVICE },
                image_sha256: sha256(IMAGE_BYTES),
                manifest_sha256: [0; SHA256_BYTES],
            };
            manifest.manifest_sha256 = sha256(&manifest.canonical_bytes());
            let malformed = TrustedDriver {
                manifest,
                pinned_manifest_sha256: manifest.manifest_sha256,
            };
            assert_eq!(
                select_driver(&[malformed], malformed.manifest.hardware),
                DriverSelection::NoTrustedDriver,
            );
        }
    }

    #[test]
    fn selection_fails_closed_on_ambiguity_and_ineligible_entries() {
        let trusted = trusted_driver();
        let mut duplicate = trusted;
        duplicate.manifest.driver_id = 8;
        for registry in [[trusted, duplicate], [duplicate, trusted], [trusted, trusted]] {
            assert_eq!(
                select_driver(&registry, DEVICE),
                DriverSelection::AmbiguousRegistry,
            );
        }
        assert_eq!(DriverSelection::AmbiguousRegistry.label(), "ambiguous_registry");
        // Entries failing the same field rules as package verification
        // (non-zero scalars and digests, pin equal to the manifest digest)
        // are invisible to selection even on an exact match.
        for mut ineligible in [
            TrustedDriver {
                manifest: DriverManifest { driver_id: 0, ..trusted.manifest },
                ..trusted
            },
            TrustedDriver {
                manifest: DriverManifest { abi_version: 0, ..trusted.manifest },
                ..trusted
            },
            TrustedDriver {
                manifest: DriverManifest { signing_key_id: 0, ..trusted.manifest },
                ..trusted
            },
            TrustedDriver {
                manifest: DriverManifest { release_sequence: 0, ..trusted.manifest },
                ..trusted
            },
            TrustedDriver {
                manifest: DriverManifest {
                    image_sha256: [0; SHA256_BYTES],
                    ..trusted.manifest
                },
                ..trusted
            },
            TrustedDriver {
                manifest: DriverManifest {
                    manifest_sha256: [0; SHA256_BYTES],
                    ..trusted.manifest
                },
                // Zero pin stays mismatched after the loop recomputes the
                // manifest digest, so this entry remains ineligible.
                pinned_manifest_sha256: [0; SHA256_BYTES],
            },
            TrustedDriver {
                manifest: trusted.manifest,
                pinned_manifest_sha256: [0x5a; SHA256_BYTES],
            },
        ] {
            ineligible.manifest.manifest_sha256 =
                sha256(&ineligible.manifest.canonical_bytes());
            assert_eq!(select_driver(&[ineligible], DEVICE), DriverSelection::NoTrustedDriver);
        }
    }

    /// Minimal in-memory release store for typed-authorization tests.
    /// Commit only advances from the exact current anchor.
    struct TestReleaseStore {
        anchor: driver_release::ReleaseAnchor,
        slots: [[u8; driver_release::RECORD_BYTES]; 2],
    }

    impl TestReleaseStore {
        fn provisioned() -> Self {
            Self {
                anchor: driver_release::ReleaseAnchor::PROVISIONED_EMPTY,
                slots: [[0; driver_release::RECORD_BYTES]; 2],
            }
        }
    }

    impl driver_release::DriverReleaseStore for TestReleaseStore {
        fn read_anchor(
            &mut self,
            _driver_id: u32,
        ) -> Result<driver_release::ReleaseAnchor, DriverError> {
            Ok(self.anchor)
        }
        fn read_slot(
            &mut self,
            _driver_id: u32,
            slot: usize,
        ) -> Result<[u8; driver_release::RECORD_BYTES], DriverError> {
            Ok(self.slots[slot])
        }
        fn write_slot_durable(
            &mut self,
            _driver_id: u32,
            slot: usize,
            bytes: &[u8; driver_release::RECORD_BYTES],
        ) -> Result<(), DriverError> {
            self.slots[slot] = *bytes;
            Ok(())
        }
        fn commit_anchor(
            &mut self,
            _driver_id: u32,
            old: driver_release::ReleaseAnchor,
            new: driver_release::ReleaseAnchor,
        ) -> Result<(), DriverError> {
            if self.anchor == old {
                self.anchor = new;
                Ok(())
            } else {
                Err(DriverError::RollbackUnverified)
            }
        }
    }

    const PROOF_UNIT: u64 = 0xfec1_0000;

    fn full_proof_bundle<const N: usize>(
        ledger: &ResourceLedger<N>,
        domain_lease: ResourceLease,
    ) -> DmaProofBundle {
        use dma_proof::{
            GroupIsolationProof, InterruptRemapProof, MappingsValidated, TablesValidated,
            UnitEnableProof,
        };
        DmaProofBundle::collect(
            ledger,
            domain_lease,
            TablesValidated::validate(1, 1).unwrap(),
            UnitEnableProof::validate(1, 1).unwrap(),
            InterruptRemapProof::validate(1, 1).unwrap(),
            GroupIsolationProof::validate(domain_lease.owner().segment, PROOF_UNIT, 1, 1).unwrap(),
            MappingsValidated::validate(1, 1).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn authorization_consumes_only_typed_bound_evidence() {
        use ed25519_dalek::{Signer, SigningKey};

        let signing = SigningKey::from_bytes(&[37; 32]);
        let key = TrustedSigningKey {
            key_id: 1,
            public_key: signing.verifying_key().to_bytes(),
        };
        let trusted = trusted_driver();
        let manifest_bytes = trusted.manifest.canonical_bytes();
        let signature = signing.sign(&manifest_bytes).to_bytes();
        let package = DriverPackage {
            manifest: &trusted.manifest,
            manifest_bytes: &manifest_bytes,
            image_bytes: IMAGE_BYTES,
            signature: &signature,
        };
        let verified = verify_driver_package_with_registries(
            &[trusted], &[key], DEVICE, 1, package,
        )
        .unwrap();
        let discovered = DiscoveredDevice::new(DEVICE, DEVICE_A);
        let binding = DeviceBinding::bind(&verified, discovered).unwrap();
        assert_eq!(binding.location(), DEVICE_A);
        assert_eq!(binding.hardware(), DEVICE);
        let mut store = TestReleaseStore::provisioned();
        let token = verified.authorize_release_token(&mut store).unwrap();
        assert_eq!(token.driver_id(), 7);
        assert_eq!(token.release_sequence(), 1);

        let mut ledger = ResourceLedger::<4>::new();
        let lease = ledger
            .claim(
                DEVICE_A,
                HardwareResource::Memory { base: 0x1000, length: 0x1000 },
            )
            .unwrap();
        let domain_lease = ledger
            .claim(
                DEVICE_A,
                HardwareResource::DmaDomain {
                    segment: DEVICE_A.segment,
                    domain: 3,
                },
            )
            .unwrap();
        let bundle = full_proof_bundle(&ledger, domain_lease);
        let authorized = authorize_selected_driver(
            &[trusted], &binding, &verified, &token, &mut store, &ledger,
            &[lease, domain_lease],
            Some(&bundle),
        )
        .unwrap();
        assert_eq!(authorized.driver_id(), 7);
        assert_eq!(authorized.release_sequence(), 1);
        assert_eq!(authorized.abi_version(), 1);
        assert_eq!(token.generation(), 1);

        // The same gates yield the sealed admission the supervisor loads
        // from; it names the bound function and the selected driver
        // (ADR-0159).
        let admission = admit_selected_driver(
            &[trusted], &binding, &verified, &token, &mut store, &ledger,
            &[lease, domain_lease],
            Some(&bundle),
        )
        .unwrap();
        assert_eq!(admission.location(), DEVICE_A);
        assert_eq!(admission.driver(), authorized);
        assert_eq!(admission.dma_domain(), 3);
        assert_eq!(admission.dma_unit(), PROOF_UNIT);
        assert_eq!(admission.release_generation(), token.generation());
        // The anchor advancing after minting (a newer release committed)
        // makes the admission stale before it is used (ADR-0162).
        let stale = admit_selected_driver(
            &[trusted], &binding, &verified, &token, &mut store, &ledger,
            &[lease, domain_lease],
            Some(&bundle),
        )
        .unwrap();
        store.anchor.generation += 1;
        assert_eq!(
            driver_lifecycle::DriverInstance::load(stale, &mut store, 0).err(),
            Some(driver_lifecycle::LifecycleError::Unauthorized(DriverError::RollbackUnverified)),
        );
        store.anchor.generation -= 1;
        let mut instance = driver_lifecycle::DriverInstance::load(admission, &mut store, 0).unwrap();
        assert_eq!((instance.device(), instance.driver_id()), (DEVICE_A, 7));
        // Only the domain id the DMA proof covered may be attached
        // (ADR-0160).
        let mut masked = group_audit::fake::FakeFunction::endpoint(
            DEVICE_A.segment,
            DEVICE_A.bus,
            DEVICE_A.device,
            DEVICE_A.function,
        );
        masked.command = 0x400;
        // The readbacks first check the function is the one admitted (ADR-0195).
        let admitted = instance.host_test_function(&[]);
        masked.id = admitted.id;
        masked.overrides = admitted.overrides;
        instance.confirm_interrupts_masked(&group_audit::fake::FakeConfig::new(&[masked])).unwrap();
        instance.confirm_device_quiesced(&group_audit::fake::FakeConfig::new(&[masked])).unwrap();
        instance.host_test_confirm_registers(true).unwrap();
        let vector_lease = ledger.claim(DEVICE_A, HardwareResource::Interrupt { vector: 0x45 }).unwrap();
        instance.record_handler_installed(&ledger, vector_lease).unwrap();
        assert_eq!(instance.vector(), Some(0x45));
        let pci = crate::dma_protection::PciDevice {
            segment: DEVICE_A.segment,
            bus: DEVICE_A.bus,
            device: DEVICE_A.device,
            function: DEVICE_A.function,
        };
        let attached = |unit, id| {
            crate::dma_protection::DetachTarget::host_test_fixture(
                unit,
                crate::dma_protection::IommuFamily::IntelVtd,
                pci,
                id,
            )
        };
        for (unit, id) in [(PROOF_UNIT, 4), (PROOF_UNIT + 0x1000, 3)] {
            assert_eq!(
                instance.record_dma_attached(attached(unit, id)),
                Err(driver_lifecycle::LifecycleError::DmaDomainNotAdmitted),
            );
        }
        instance.record_dma_attached(attached(PROOF_UNIT, 3)).unwrap();
        assert_eq!(
            admit_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger,
                &[lease],
                Some(&bundle),
            ),
            Err(DriverError::IsolationUnavailable),
        );
        assert_eq!(
            admit_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger,
                &[lease, domain_lease],
                None,
            ),
            Err(DriverError::IsolationUnavailable),
        );

        // Full-manifest registry equality: a registry entry colliding on
        // the driver/release/ABI triple and hardware but carrying a
        // different image digest (and thus a different manifest digest)
        // must not authorize this package.
        let mut colliding = trusted;
        colliding.manifest.image_sha256 = sha256(b"colliding image bytes");
        colliding.manifest.manifest_sha256 =
            sha256(&colliding.manifest.canonical_bytes());
        colliding.pinned_manifest_sha256 = colliding.manifest.manifest_sha256;
        assert_eq!(
            authorize_selected_driver(
                &[colliding], &binding, &verified, &token, &mut store, &ledger,
                &[lease, domain_lease],
                Some(&bundle),
            ),
            Err(DriverError::NotTrusted),
        );

        // Token freshness: once the anchor generation advances past the
        // minting generation, the retained token is stale and refused.
        store.anchor.generation = 2;
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger,
                &[lease, domain_lease],
                Some(&bundle),
            ),
            Err(DriverError::RollbackUnverified),
        );
        store.anchor.generation = 1;

        // A lease minted by another ledger instance never satisfies
        // ownership here, even with an identically shaped live claim.
        let mut other_ledger = ResourceLedger::<4>::new();
        let foreign_lease = other_ledger
            .claim(
                DEVICE_A,
                HardwareResource::Memory { base: 0x1000, length: 0x1000 },
            )
            .unwrap();
        assert!(!ledger.owns(foreign_lease));
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger,
                &[foreign_lease, domain_lease],
                Some(&bundle),
            ),
            Err(DriverError::ResourceConflict),
        );

        // Binding refuses a package minted for a different device tuple
        // or an out-of-range PCI location.
        let other = PciIdentity { revision: DEVICE.revision ^ 1, ..DEVICE };
        assert_eq!(
            DeviceBinding::bind(
                &verified,
                DiscoveredDevice::new(other, DEVICE_A),
            ),
            Err(DriverError::NotTrusted),
        );
        assert_eq!(
            DeviceBinding::bind(
                &verified,
                DiscoveredDevice::new(
                    DEVICE,
                    PciLocation { function: 8, ..DEVICE_A },
                ),
            ),
            Err(DriverError::NotTrusted),
        );

        // A release token minted for another package cannot authorize
        // this binding (digest/driver binding fails closed).
        let mut other_trusted = trusted;
        other_trusted.manifest.driver_id = 8;
        other_trusted.manifest.manifest_sha256 =
            sha256(&other_trusted.manifest.canonical_bytes());
        other_trusted.pinned_manifest_sha256 =
            other_trusted.manifest.manifest_sha256;
        let other_bytes = other_trusted.manifest.canonical_bytes();
        let other_signature = signing.sign(&other_bytes).to_bytes();
        let other_verified = verify_driver_package_with_registries(
            &[other_trusted], &[key], DEVICE, 1,
            DriverPackage {
                manifest: &other_trusted.manifest,
                manifest_bytes: &other_bytes,
                image_bytes: IMAGE_BYTES,
                signature: &other_signature,
            },
        )
        .unwrap();
        // Registry selection must still be the bound driver: authorizing
        // against a registry without it fails before token checks.
        let other_token = other_verified
            .authorize_release_token(&mut TestReleaseStore::provisioned())
            .unwrap();
        assert_eq!(
            authorize_selected_driver(
                &[], &binding, &verified, &other_token, &mut store, &ledger, &[lease],
                Some(&bundle),
            ),
            Err(DriverError::NotTrusted),
        );
        // With the real registry present, the foreign release token
        // itself is what fails the binding (digest/driver mismatch).
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &other_token, &mut store, &ledger,
                &[lease, domain_lease],
                Some(&bundle),
            ),
            Err(DriverError::NotTrusted),
        );

        // Exclusive resources: none presented, or a released lease copy,
        // both fail. The ledger copy the caller kept is stale after
        // release even though leases are Copy.
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger, &[],
                Some(&bundle),
            ),
            Err(DriverError::ResourceConflict),
        );
        ledger.release(lease).unwrap();
        assert!(!ledger.owns(lease));
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger, &[lease],
                Some(&bundle),
            ),
            Err(DriverError::ResourceConflict),
        );
        let lease = ledger
            .claim(
                DEVICE_A,
                HardwareResource::Memory { base: 0x1000, length: 0x1000 },
            )
            .unwrap();

        // DMA: detection-only state (no bundle) never passes, a correct
        // bundle without its live DmaDomain lease never passes, and a
        // bundle collected for another location never passes here.
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger, &[lease], None,
            ),
            Err(DriverError::IsolationUnavailable),
        );
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger, &[lease],
                Some(&bundle),
            ),
            Err(DriverError::IsolationUnavailable),
        );
        let foreign_lease = ledger
            .claim(
                DEVICE_B,
                HardwareResource::DmaDomain {
                    segment: DEVICE_B.segment,
                    domain: 4,
                },
            )
            .unwrap();
        let foreign = full_proof_bundle(&ledger, foreign_lease);
        assert_eq!(foreign.location(), DEVICE_B);
        assert_eq!(foreign.domain(), 4);
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger, &[lease],
                Some(&foreign),
            ),
            Err(DriverError::IsolationUnavailable),
        );
        // Stale bundle: the domain lease it captured was released and
        // re-claimed (generation bumped), so the old bundle no longer
        // matches any live attachment even though a domain-3 lease is
        // again present. A fresh bundle from the new lease passes.
        ledger.release(domain_lease).unwrap();
        let reclaimed = ledger
            .claim(
                DEVICE_A,
                HardwareResource::DmaDomain {
                    segment: DEVICE_A.segment,
                    domain: 3,
                },
            )
            .unwrap();
        assert_eq!(
            authorize_selected_driver(
                &[trusted], &binding, &verified, &token, &mut store, &ledger,
                &[lease, reclaimed],
                Some(&bundle),
            ),
            Err(DriverError::IsolationUnavailable),
        );
        let fresh_bundle = full_proof_bundle(&ledger, reclaimed);
        assert!(authorize_selected_driver(
            &[trusted], &binding, &verified, &token, &mut store, &ledger,
            &[lease, reclaimed],
            Some(&fresh_bundle),
        )
        .is_ok());

        // Ambiguous or absent registry selection can never authorize,
        // whatever typed evidence accompanies it.
        let mut duplicate = trusted;
        duplicate.manifest.driver_id = 8;
        for registry in [&[][..], &[trusted, duplicate][..]] {
            assert_eq!(
                authorize_selected_driver(
                    registry, &binding, &verified, &token, &mut store, &ledger, &[lease],
                    Some(&bundle),
                ),
                Err(DriverError::NotTrusted),
            );
        }
        // Authorization remains policy only: binding stays unavailable.
        assert!(!native_binding_available());
        assert!(trusted_registry().is_empty());
    }

    #[test]
    fn detection_facts_never_permit_dma_and_proof_bundle_requires_counts() {
        // Fully ready detection (firmware units enabled included) still
        // denies every gate: detection probes registers, it enables,
        // attaches and validates nothing.
        let facts = DmaRuntimeFacts {
            detection_ready: true,
            units_declared: 2,
            units_verified: 2,
            units_rejected: 0,
            firmware_enabled_units: 2,
        };
        let report = DmaIsolationEvidence::from_detection_facts(&facts);
        assert!(report.detection_ready);
        assert!(!report.evidence.permits_dma());
        assert_eq!(report.first_missing_gate, "remapping_table_not_validated");
        assert_eq!(report.evidence, DmaIsolationEvidence::denies_all());

        let not_ready = DmaRuntimeFacts { detection_ready: false, ..facts };
        assert_eq!(
            DmaIsolationEvidence::from_detection_facts(&not_ready)
                .first_missing_gate,
            "detection_not_ready",
        );
        let incomplete = DmaRuntimeFacts { units_verified: 1, ..facts };
        assert_eq!(
            DmaIsolationEvidence::from_detection_facts(&incomplete)
                .first_missing_gate,
            "units_incomplete",
        );
        let empty = DmaRuntimeFacts {
            units_declared: 0,
            units_verified: 0,
            firmware_enabled_units: 0,
            ..facts
        };
        assert_eq!(
            DmaIsolationEvidence::from_detection_facts(&empty).first_missing_gate,
            "units_incomplete",
        );

        // Gate tokens: every mint requires full, non-zero coverage.
        // Mismatched or zero coverage refuses at mint time, so no
        // bundle can ever carry incomplete counts.
        use dma_proof::{
            GroupIsolationProof, InterruptRemapProof, MappingsValidated, TablesValidated,
            UnitEnableProof,
        };
        assert!(TablesValidated::validate(0, 1).is_err());
        assert!(TablesValidated::validate(1, 2).is_err());
        assert!(UnitEnableProof::validate(0, 1).is_err());
        assert!(UnitEnableProof::validate(1, 0).is_err());
        assert!(InterruptRemapProof::validate(2, 1).is_err());
        assert!(MappingsValidated::validate(1, 2).is_err());
        assert!(GroupIsolationProof::validate(0, PROOF_UNIT, 0, 1).is_err());
        assert!(GroupIsolationProof::validate(0, PROOF_UNIT, 1, 2).is_err());
        // A proof that names no translating unit is refused (ADR-0161).
        assert!(GroupIsolationProof::validate(0, 0, 1, 1).is_err());
        assert!(GroupIsolationProof::validate(0, PROOF_UNIT, 1, 1).is_ok());

        // Kernel minting goes through the sealed producers only
        // (ADR-0134): a stale or partial token refuses.
        use iommu_backend::{FirmwareIommuBackend, OsEnabledUnits, OsRemappedInterrupts};
        let vtd = FirmwareIommuBackend::IntelVtd;
        let unit = [(0u16, 0xfed9_0000u64)];
        assert!(UnitEnableProof::from_units(&OsEnabledUnits::test_fixture(vtd, 1, 1, &unit, false)).is_ok());
        assert!(UnitEnableProof::from_units(&OsEnabledUnits::test_fixture(vtd, 1, 1, &unit, true)).is_err());
        assert!(UnitEnableProof::from_units(&OsEnabledUnits::test_fixture(vtd, 1, 2, &unit, false)).is_err());
        assert!(UnitEnableProof::from_units(&OsEnabledUnits::test_fixture(vtd, 0, 0, &unit, false)).is_err());
        assert!(InterruptRemapProof::from_remap(&OsRemappedInterrupts::test_fixture(vtd, 1, 1, &unit, false)).is_ok());
        assert!(InterruptRemapProof::from_remap(&OsRemappedInterrupts::test_fixture(vtd, 1, 1, &unit, true)).is_err());
        assert!(InterruptRemapProof::from_remap(&OsRemappedInterrupts::test_fixture(vtd, 0, 1, &unit, false)).is_err());
        use dma_validator::{MappingAudit, TableAudit};
        assert!(TablesValidated::from_audit(&TableAudit::test_fixture(0)).is_err());
        assert!(MappingsValidated::from_audit(&MappingAudit::test_fixture(0)).is_err());
        assert!(TablesValidated::from_audit(&TableAudit::test_fixture(3)).is_ok());

        // Collect derives domain/ledger/generation from a live claim:
        // a foreign-ledger lease, a released lease, a mem-only lease,
        // or a group proof for the wrong segment all refuse.
        let mut proof_ledger = ResourceLedger::<4>::new();
        let proof_lease = proof_ledger
            .claim(
                DEVICE_A,
                HardwareResource::DmaDomain {
                    segment: DEVICE_A.segment,
                    domain: 3,
                },
            )
            .unwrap();
        let valid_tokens = || {
            (
                TablesValidated::validate(1, 1).unwrap(),
                UnitEnableProof::validate(1, 1).unwrap(),
                InterruptRemapProof::validate(1, 1).unwrap(),
                GroupIsolationProof::validate(DEVICE_A.segment, PROOF_UNIT, 1, 1).unwrap(),
                MappingsValidated::validate(1, 1).unwrap(),
            )
        };
        let (t, u, i, g, m) = valid_tokens();
        let mut foreign_ledger = ResourceLedger::<2>::new();
        let foreign_lease = foreign_ledger
            .claim(
                DEVICE_A,
                HardwareResource::DmaDomain {
                    segment: DEVICE_A.segment,
                    domain: 3,
                },
            )
            .unwrap();
        assert_eq!(
            DmaProofBundle::collect(&proof_ledger, foreign_lease, t, u, i, g, m),
            Err(DriverError::IsolationUnavailable),
        );
        let (t, u, i, g, m) = valid_tokens();
        let mem_lease = proof_ledger
            .claim(
                DEVICE_A,
                HardwareResource::Memory { base: 0x2000, length: 0x1000 },
            )
            .unwrap();
        assert_eq!(
            DmaProofBundle::collect(&proof_ledger, mem_lease, t, u, i, g, m),
            Err(DriverError::IsolationUnavailable),
        );
        let (t, u, i, _g, m) = valid_tokens();
        assert_eq!(
            DmaProofBundle::collect(
                &proof_ledger,
                proof_lease,
                t,
                u,
                i,
                GroupIsolationProof::validate(DEVICE_A.segment + 1, PROOF_UNIT, 1, 1).unwrap(),
                m,
            ),
            Err(DriverError::IsolationUnavailable),
        );

        let bundle = full_proof_bundle(&proof_ledger, proof_lease);
        assert_eq!(bundle.location(), DEVICE_A);
        assert_eq!(bundle.domain(), 3);
        assert_eq!(bundle.ledger_id(), proof_lease.ledger_id());
        assert_eq!(bundle.domain_generation(), proof_lease.generation());
        assert!(bundle.counts_complete());
        assert!(DmaIsolationEvidence::from_validated_runtime(&bundle)
            .map(|evidence| evidence.permits_dma())
            .unwrap_or(false));
    }

    #[test]
    fn identity_slots_count_overflow_without_storing_or_losing_count() {
        let mut slots = DisplayIdentitySlots::<2>::new();
        assert!(slots.is_complete());
        assert_eq!(slots.count(), 0);
        let first = DiscoveredDevice::new(DEVICE, DEVICE_A);
        assert_eq!(slots.record(first), (0, true));
        assert!(slots.is_complete());
        let second = DiscoveredDevice::new(
            PciIdentity { device_id: 0x2222, ..DEVICE },
            DEVICE_B,
        );
        assert_eq!(slots.record(second), (1, true));
        assert!(slots.is_complete());
        // Beyond the bound: counted, indexed, not stored, incomplete.
        let third = DiscoveredDevice::new(
            PciIdentity { device_id: 0x3333, ..DEVICE },
            DEVICE_A,
        );
        assert_eq!(slots.record(third), (2, false));
        assert_eq!(slots.record(third), (3, false));
        assert_eq!(slots.count(), 4);
        assert_eq!(slots.stored_count(), 2);
        assert!(!slots.is_complete());
        assert_eq!(slots.devices(), &[Some(first), Some(second)]);
        // A skipped (non-type-0) function counts and breaks completeness
        // even when nothing was ever stored.
        let mut skipped_only = DisplayIdentitySlots::<2>::new();
        skipped_only.record_skipped();
        assert_eq!(skipped_only.count(), 1);
        assert_eq!(skipped_only.stored_count(), 0);
        assert!(!skipped_only.is_complete());
        // A zero-bound slot store retains nothing but still counts.
        let mut none = DisplayIdentitySlots::<0>::new();
        assert_eq!(none.record(first), (0, false));
        assert_eq!(DisplayIdentitySlots::<0>::default().count(), 0);
        assert!(!none.is_complete());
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
    fn quiesced_group_peers_are_held_for_the_life_of_the_domain() {
        let quiesce = |location: PciLocation| HardwareResource::QuiescedFunction {
            segment: location.segment,
            bus: location.bus,
            device: location.device,
            function: location.function,
        };
        let device_c = PciLocation { device: 4, ..DEVICE_B };
        let mut ledger = ResourceLedger::<6>::new();
        // Malformed, self, and cross-segment holds are invalid.
        assert_eq!(
            ledger.claim(DEVICE_A, HardwareResource::QuiescedFunction { segment: 0, bus: 0, device: 32, function: 0 }),
            Err(DriverError::InvalidResource)
        );
        assert_eq!(
            ledger.claim(DEVICE_A, HardwareResource::QuiescedFunction { segment: 0, bus: 0, device: 3, function: 8 }),
            Err(DriverError::InvalidResource)
        );
        assert_eq!(ledger.claim(DEVICE_A, quiesce(DEVICE_A)), Err(DriverError::InvalidResource));
        assert_eq!(
            ledger.claim(DEVICE_A, quiesce(PciLocation { segment: 1, ..DEVICE_B })),
            Err(DriverError::InvalidResource)
        );
        // A function that already claims resources cannot be held.
        let c_irq = ledger.claim(device_c, HardwareResource::Interrupt { vector: 0x40 }).unwrap();
        assert_eq!(ledger.claim(DEVICE_A, quiesce(device_c)), Err(DriverError::ResourceConflict));
        ledger.release(c_irq).unwrap();

        let domain = ledger
            .claim(DEVICE_A, HardwareResource::DmaDomain { segment: 0, domain: 1 })
            .unwrap();
        let hold = ledger.claim(DEVICE_A, quiesce(DEVICE_B)).unwrap();
        assert!(ledger.holds_quiesced(DEVICE_A, DEVICE_B));
        assert!(!ledger.holds_quiesced(DEVICE_B, DEVICE_A));
        // Only the holder's own claim counts.
        assert!(!ledger.holds_quiesced(device_c, DEVICE_B));
        assert!(!ledger.holds_quiesced(DEVICE_A, device_c));
        // Nobody else can hold it, and it cannot claim for itself.
        assert_eq!(ledger.claim(device_c, quiesce(DEVICE_B)), Err(DriverError::ResourceConflict));
        assert_eq!(
            ledger.claim(DEVICE_B, HardwareResource::Interrupt { vector: 0x41 }),
            Err(DriverError::ResourceConflict)
        );
        assert_eq!(
            ledger.claim(DEVICE_B, HardwareResource::DmaDomain { segment: 0, domain: 2 }),
            Err(DriverError::ResourceConflict)
        );
        // The hold outlives nothing it protects: release the domain first.
        assert_eq!(ledger.release(hold), Err(DriverError::ResourceConflict));
        assert!(ledger.holds_quiesced(DEVICE_A, DEVICE_B));
        ledger.release(domain).unwrap();
        ledger.release(hold).unwrap();
        assert!(!ledger.holds_quiesced(DEVICE_A, DEVICE_B));
        ledger.claim(DEVICE_B, HardwareResource::Interrupt { vector: 0x41 }).unwrap();
        // Holds without a domain release freely; other owners' domains
        // do not pin them.
        let other_domain = ledger
            .claim(device_c, HardwareResource::DmaDomain { segment: 0, domain: 3 })
            .unwrap();
        let loose = ledger.claim(DEVICE_A, quiesce(PciLocation { function: 1, ..DEVICE_A })).unwrap();
        assert_eq!(ledger.release(loose), Ok(()));
        ledger.release(other_domain).unwrap();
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

    #[test]
    fn a_slot_is_held_by_any_claim_below_it_and_by_a_quiesced_peer_below_it() {
        let below = |bus: u8, device: u8, function: u8| PciLocation { segment: 0, bus, device, function };
        let mut ledger = ResourceLedger::<8>::new();
        assert_eq!(ledger.holder_below(0, 2, 4), None);
        // A claim on another segment or outside the range does not hold it.
        let other_segment = PciLocation { segment: 1, ..below(3, 0, 0) };
        let far = ledger.claim(other_segment, HardwareResource::Interrupt { vector: 0x50 }).unwrap();
        let above = ledger.claim(below(1, 0, 0), HardwareResource::Interrupt { vector: 0x51 }).unwrap();
        let after = ledger.claim(below(5, 0, 0), HardwareResource::Interrupt { vector: 0x52 }).unwrap();
        assert_eq!(ledger.holder_below(0, 2, 4), None);
        // Any function, any device, any bus of the range.
        for owner in [below(2, 0, 0), below(4, 31, 7), below(3, 5, 2)] {
            let lease = ledger.claim(owner, HardwareResource::Memory { base: 0x1000, length: 0x100 }).unwrap();
            assert_eq!(ledger.holder_below(0, 2, 4), Some(SlotHolder::Owner(owner)));
            ledger.release(lease).unwrap();
            assert_eq!(ledger.holder_below(0, 2, 4), None);
        }
        // An owner outside the slot holding a function inside it quiesced.
        let peer = below(3, 0, 1);
        let hold = ledger
            .claim(below(1, 0, 0), HardwareResource::QuiescedFunction { segment: 0, bus: 3, device: 0, function: 1 })
            .unwrap();
        assert_eq!(ledger.holder_below(0, 2, 4), Some(SlotHolder::QuiescedPeer { owner: below(1, 0, 0), peer }));
        assert_eq!(ledger.holder_below(0, 4, 4), None);
        ledger.release(hold).unwrap();
        for lease in [far, above, after] {
            ledger.release(lease).unwrap();
        }
        assert_eq!(ledger.holder_below(0, 0, 255), None);
    }

    #[test]
    fn the_address_map_lists_live_ranges_and_refuses_overlap() {
        let at = |bus: u8, function: u8| PciLocation { segment: 0, bus, device: 0, function };
        let mut map = ResourceLedger::<4>::new();
        assert_eq!(map.address_ranges().count(), 0);
        let card = map.claim(at(2, 0), HardwareResource::Memory { base: 0xfe80_0000, length: 0x10_0000 }).unwrap();
        let io = map.claim(at(2, 1), HardwareResource::IoPort { base: 0x1000, length: 0x20 }).unwrap();
        // Interrupts and domains are not address space.
        let vector = map.claim(at(2, 0), HardwareResource::Interrupt { vector: 0x60 }).unwrap();
        let mut ranges: Vec<_> = map.address_ranges().collect();
        ranges.sort_unstable();
        assert_eq!(ranges, [(0x1000, 0x20, true), (0xfe80_0000, 0x10_0000, false)]);
        // Any overlap with a live range is refused, to any owner, and an
        // adjacent range is not an overlap.
        for (base, length) in [(0xfe80_0000, 0x10_0000), (0xfe8f_f000, 0x1000), (0xfe70_0000, 0x10_0001)] {
            assert_eq!(
                map.claim(at(3, 0), HardwareResource::Memory { base, length }),
                Err(DriverError::ResourceConflict),
            );
        }
        assert_eq!(map.claim(at(3, 0), HardwareResource::IoPort { base: 0x101f, length: 1 }), Err(DriverError::ResourceConflict));
        let next = map.claim(at(3, 0), HardwareResource::Memory { base: 0xfe90_0000, length: 0x10_0000 }).unwrap();
        assert_eq!(map.memory_of(card), Some((0xfe80_0000, 0x10_0000)));
        // Released ranges are free again.
        for lease in [card, io, vector, next] {
            map.release(lease).unwrap();
        }
        assert_eq!(map.address_ranges().count(), 0);
        let again = map.claim(at(3, 0), HardwareResource::Memory { base: 0xfe80_0000, length: 0x10_0000 }).unwrap();
        assert_eq!(map.memory_of(card), None);
        assert_eq!(map.memory_of(again), Some((0xfe80_0000, 0x10_0000)));
    }
}
