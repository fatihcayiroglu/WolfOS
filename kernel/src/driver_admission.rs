//! Automatic driver admission: the staged front end that turns a discovered
//! PCI function into a sealed [`DriverAdmission`].
//!
//! It owns the work that has to happen in a fixed order around the one
//! authorization gate, and reports which stage refused:
//!
//! 1. unique, eligible registry selection for the full PCI identity;
//! 2. a package for that function is present;
//! 3. loader ABI, package integrity and the manifest signature;
//! 4. the verified package bound to the discovered function;
//! 5. a DMA proof source that measures this function at all;
//! 6. exclusive ownership of every requested resource, all or nothing;
//! 7. a DMA proof bundle bound to this function and its claimed domain;
//! 8. the durable release floor, which may advance irreversibly;
//! 9. [`admit_selected_driver`], the canonical gate, which re-checks
//!    selection, binding, release freshness, leases and the DMA proof.
//!
//! This module assembles no authorization evidence of its own: the gate is
//! the only place that does (ADR-0204). The steps that change nothing run
//! first. Claims are rolled back on any later refusal, and the
//! irreversible release step runs only once every reversible check has
//! passed, so a refusal for isolation or resources never moves the floor.
//! A refusal from the gate itself comes after that step and is reported at
//! the release stage, because the floor may already have moved.
//!
//! With the production registries empty, every function is refused at the
//! registry stage and nothing is bound. Production also has no package
//! source, no provisioned release store and no DMA proof source, so each of
//! those stages refuses on its own as well.

use super::driver_release::{DriverReleaseStore, RECORD_BYTES, ReleaseAnchor};
#[cfg(test)]
use super::DriverInitTransaction;
use super::{
    DeviceBinding, DiscoveredDevice, DmaProofBundle, DriverAdmission, DriverError,
    DriverPackage, DriverSelection, HardwareResource, PciIdentity,
    PciLocation, ResourceLease, ResourceLedger, TrustedDriver, TrustedSigningKey,
    VerifiedDriverPackage, admit_selected_driver, bound_dma_evidence, select_driver,
    trusted_registry, trusted_signing_keys, verify_driver_package_with_registries,
};

/// The most resources one admission may claim.
pub const MAX_RESOURCES: usize = 8;

/// The loader ABI this kernel would load drivers against.
pub const LOADER_ABI: u16 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmissionStage {
    Registry,
    Package,
    Abi,
    Integrity,
    Signature,
    Isolation,
    Resources,
    Release,
}

impl AdmissionStage {
    #[cfg(test)]
    pub const ALL: [Self; 8] = [
        Self::Registry,
        Self::Package,
        Self::Abi,
        Self::Integrity,
        Self::Signature,
        Self::Isolation,
        Self::Resources,
        Self::Release,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Registry => "registry",
            Self::Package => "package",
            Self::Abi => "abi",
            Self::Integrity => "integrity",
            Self::Signature => "signature",
            Self::Isolation => "isolation",
            Self::Resources => "resources",
            Self::Release => "release",
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub stage: AdmissionStage,
    pub error: DriverError,
}

fn refuse<T>(stage: AdmissionStage, error: DriverError) -> Result<T, Refusal> {
    Err(Refusal { stage, error })
}

/// One discovered PCI function, identified by everything the registry pins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Candidate {
    pub location: PciLocation,
    pub hardware: PciIdentity,
}

/// The trust anchors an admission is judged against.
pub struct Registries<'r> {
    drivers: &'r [TrustedDriver],
    keys: &'r [TrustedSigningKey],
}

impl Registries<'static> {
    /// The reviewed production registries. Both are empty until reviewed
    /// drivers and public keys are explicitly provisioned.
    pub fn production() -> Self {
        Self {
            drivers: trusted_registry(),
            keys: trusted_signing_keys(),
        }
    }
}

impl<'r> Registries<'r> {
    pub fn driver_count(&self) -> usize {
        self.drivers.len()
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    #[cfg(test)]
    fn for_test(drivers: &'r [TrustedDriver], keys: &'r [TrustedSigningKey]) -> Self {
        Self { drivers, keys }
    }
}

/// Where DMA isolation proof for a function comes from. The front end asks
/// [`Self::measures`] before it claims anything, and asks for the bundle
/// only once the function holds its DMA domain, because a bundle captures
/// the live domain lease it was measured for.
pub trait DmaProofSource {
    /// Whether this source measures isolation for `location` at all.
    fn measures(&self, location: PciLocation) -> bool;

    /// The proof bundle for the domain `domain_lease` holds, or `None`.
    fn collect<const N: usize>(
        &mut self,
        ledger: &ResourceLedger<N>,
        domain_lease: ResourceLease,
    ) -> Option<DmaProofBundle>;
}

/// Production has no DMA validator wired to live hardware, so it measures
/// nothing and every function is refused at the isolation stage.
pub struct NoDmaProof;

impl DmaProofSource for NoDmaProof {
    fn measures(&self, _location: PciLocation) -> bool {
        false
    }

    fn collect<const N: usize>(
        &mut self,
        _ledger: &ResourceLedger<N>,
        _domain_lease: ResourceLease,
    ) -> Option<DmaProofBundle> {
        None
    }
}

/// Everything the caller presents for one function.
pub struct AdmissionRequest<'a, 'q> {
    pub candidate: Candidate,
    pub loader_abi: u16,
    pub package: Option<DriverPackage<'a>>,
    pub resources: &'q [HardwareResource],
}

/// A function that passed every stage: the sealed admission the canonical
/// gate issued, its verified package, the leases it owns and an authorized
/// initialization journal. The kernel has no driver loader that consumes an
/// admission yet, so only tests read these today.
pub struct Admission<'a> {
    #[cfg(test)]
    candidate: Candidate,
    admission: DriverAdmission,
    package: VerifiedDriverPackage<'a>,
    leases: [Option<ResourceLease>; MAX_RESOURCES],
    #[cfg(test)]
    transaction: DriverInitTransaction,
}

impl<'a> Admission<'a> {
    #[cfg(test)]
    pub const fn candidate(&self) -> Candidate {
        self.candidate
    }

    /// The sealed admission issued by [`admit_selected_driver`].
    pub const fn admission(&self) -> &DriverAdmission {
        &self.admission
    }

    pub const fn package(&self) -> &VerifiedDriverPackage<'a> {
        &self.package
    }

    #[cfg(test)]
    pub fn lease_count(&self) -> usize {
        self.leases.iter().flatten().count()
    }

    #[cfg(test)]
    pub fn transaction(&mut self) -> &mut DriverInitTransaction {
        &mut self.transaction
    }

    /// Give every resource back. The release floor stays where it is,
    /// because advancing it is irreversible by design.
    pub fn withdraw<const N: usize>(
        self,
        ledger: &mut ResourceLedger<N>,
    ) -> Result<(), DriverError> {
        release_all(ledger, &self.leases)
    }
}

/// Give back every lease, newest first, except that the DMA domain goes
/// before anything else: the ledger keeps quiesced group peers held while
/// their owner still holds a domain, so the domain has to be released
/// first or those peers would leak.
fn release_all<const N: usize>(
    ledger: &mut ResourceLedger<N>,
    leases: &[Option<ResourceLease>; MAX_RESOURCES],
) -> Result<(), DriverError> {
    // Read which lease is the domain before anything is released, since a
    // released lease no longer reads back as one.
    let is_domain = leases.map(|lease| lease.is_some_and(|lease| ledger.domain_of(lease).is_some()));
    let mut outcome = Ok(());
    for domain_pass in [true, false] {
        for (lease, domain) in leases.iter().zip(is_domain).rev() {
            let Some(lease) = lease else { continue };
            if domain != domain_pass {
                continue;
            }
            if let Err(error) = ledger.release(*lease) {
                outcome = Err(error);
            }
        }
    }
    outcome
}

/// Give back every claim, then refuse. A failed release is reported in
/// place of the original reason, because a leaked claim is the worse fault.
fn roll_back<T, const N: usize>(
    ledger: &mut ResourceLedger<N>,
    leases: &[Option<ResourceLease>; MAX_RESOURCES],
    stage: AdmissionStage,
    error: DriverError,
) -> Result<T, Refusal> {
    let error = release_all(ledger, leases).err().unwrap_or(error);
    refuse(stage, error)
}

fn signature_stage(error: DriverError) -> AdmissionStage {
    match error {
        DriverError::NotTrusted => AdmissionStage::Registry,
        DriverError::IncompatibleAbi => AdmissionStage::Abi,
        DriverError::SignatureUnverified => AdmissionStage::Signature,
        _ => AdmissionStage::Integrity,
    }
}

/// A request must name exactly one DMA domain, in the function's own PCI
/// segment, and at most `MAX_RESOURCES` resources in total. Returns the
/// position of the domain in the request.
fn check_resource_request(
    location: PciLocation,
    resources: &[HardwareResource],
) -> Result<usize, DriverError> {
    if resources.is_empty() || resources.len() > MAX_RESOURCES {
        return Err(DriverError::InvalidResource);
    }
    let mut domains = resources
        .iter()
        .enumerate()
        .filter(|(_, resource)| matches!(resource, HardwareResource::DmaDomain { .. }));
    match (domains.next(), domains.next()) {
        (Some((index, HardwareResource::DmaDomain { segment, .. })), None)
            if *segment == location.segment =>
        {
            Ok(index)
        }
        _ => Err(DriverError::InvalidResource),
    }
}

/// Run the whole admission pipeline for one function. The only
/// authorization is [`admit_selected_driver`]; every stage before it either
/// changes nothing or is rolled back.
pub fn admit<'a, const N: usize>(
    registries: &Registries<'_>,
    request: AdmissionRequest<'a, '_>,
    ledger: &mut ResourceLedger<N>,
    store: &mut impl DriverReleaseStore,
    proof: &mut impl DmaProofSource,
) -> Result<Admission<'a>, Refusal> {
    let candidate = request.candidate;
    if !matches!(
        select_driver(registries.drivers, candidate.hardware),
        DriverSelection::Selected { .. }
    ) {
        return refuse(AdmissionStage::Registry, DriverError::NotTrusted);
    }
    let Some(package) = request.package else {
        return refuse(AdmissionStage::Package, DriverError::NotTrusted);
    };
    let verified = match verify_driver_package_with_registries(
        registries.drivers,
        registries.keys,
        candidate.hardware,
        request.loader_abi,
        package,
    ) {
        Ok(verified) => verified,
        Err(error) => return refuse(signature_stage(error), error),
    };
    let binding = match DeviceBinding::bind(
        &verified,
        DiscoveredDevice::new(candidate.hardware, candidate.location),
    ) {
        Ok(binding) => binding,
        // Selection and verification already matched the identity, so
        // what is left to refuse here is the location itself.
        Err(_) => return refuse(AdmissionStage::Resources, DriverError::InvalidResource),
    };
    if !proof.measures(candidate.location) {
        return refuse(AdmissionStage::Isolation, DriverError::IsolationUnavailable);
    }
    let domain_index = match check_resource_request(candidate.location, request.resources) {
        Ok(index) => index,
        Err(error) => return refuse(AdmissionStage::Resources, error),
    };

    let mut leases = [None; MAX_RESOURCES];
    for (slot, resource) in leases.iter_mut().zip(request.resources) {
        match ledger.claim(candidate.location, *resource) {
            Ok(lease) => *slot = Some(lease),
            Err(error) => return roll_back(ledger, &leases, AdmissionStage::Resources, error),
        }
    }
    let count = request.resources.len();
    let Some(domain_lease) = leases[domain_index] else {
        return roll_back(ledger, &leases, AdmissionStage::Resources, DriverError::InvalidResource);
    };
    // Every slot below `count` holds a claim; the tail repeats the domain
    // lease only to fill the array and is never read past `count`.
    let mut claimed = [domain_lease; MAX_RESOURCES];
    for (slot, lease) in claimed.iter_mut().zip(leases.iter().flatten()) {
        *slot = *lease;
    }
    let held = &claimed[..count];

    let Some(bundle) = proof.collect(ledger, domain_lease) else {
        return roll_back(
            ledger,
            &leases,
            AdmissionStage::Isolation,
            DriverError::IsolationUnavailable,
        );
    };
    if let Err(error) = bound_dma_evidence(&bundle, candidate.location, ledger, held) {
        return roll_back(ledger, &leases, AdmissionStage::Isolation, error);
    }

    let release = match verified.authorize_release_token(store) {
        Ok(release) => release,
        Err(error) => return roll_back(ledger, &leases, AdmissionStage::Release, error),
    };

    let admission = match admit_selected_driver(
        registries.drivers,
        &binding,
        &verified,
        &release,
        store,
        ledger,
        held,
        Some(&bundle),
    ) {
        Ok(admission) => admission,
        // The floor may already have moved, so whatever the gate refuses is
        // reported at the release stage; the error still says why.
        Err(error) => return roll_back(ledger, &leases, AdmissionStage::Release, error),
    };
    Ok(Admission {
        #[cfg(test)]
        candidate,
        #[cfg(test)]
        transaction: DriverInitTransaction::new(admission.evidence()),
        admission,
        package: verified,
        leases,
    })
}

/// The release store before platform provisioning: every read and write
/// fails, so no release floor can be checked or advanced.
pub struct UnprovisionedReleaseStore;

impl DriverReleaseStore for UnprovisionedReleaseStore {
    fn read_anchor(&mut self, _driver_id: u32) -> Result<ReleaseAnchor, DriverError> {
        Err(DriverError::RollbackUnverified)
    }

    fn read_slot(
        &mut self,
        _driver_id: u32,
        _slot: usize,
    ) -> Result<[u8; RECORD_BYTES], DriverError> {
        Err(DriverError::RollbackUnverified)
    }

    fn write_slot_durable(
        &mut self,
        _driver_id: u32,
        _slot: usize,
        _bytes: &[u8; RECORD_BYTES],
    ) -> Result<(), DriverError> {
        Err(DriverError::RollbackUnverified)
    }

    fn commit_anchor(
        &mut self,
        _driver_id: u32,
        _old: ReleaseAnchor,
        _new: ReleaseAnchor,
    ) -> Result<(), DriverError> {
        Err(DriverError::RollbackUnverified)
    }
}

/// Admit one discovered function with what production has today: the
/// reviewed registries, no package source, no provisioned release store and
/// no DMA proof source.
pub fn admit_discovered<const N: usize>(
    candidate: Candidate,
    ledger: &mut ResourceLedger<N>,
) -> Result<Admission<'static>, Refusal> {
    admit(
        &Registries::production(),
        AdmissionRequest {
            candidate,
            loader_abi: LOADER_ABI,
            package: None,
            resources: &[],
        },
        ledger,
        &mut UnprovisionedReleaseStore,
        &mut NoDmaProof,
    )
}

/// Running counts for one admission pass.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AdmissionTally {
    pub functions: u32,
    pub bound: u32,
    pub refused: [u32; 8],
}

impl AdmissionTally {
    pub fn record<T>(&mut self, outcome: &Result<T, Refusal>) {
        self.functions += 1;
        match outcome {
            Ok(_) => self.bound += 1,
            Err(refusal) => self.refused[refusal.stage.index()] += 1,
        }
    }

    pub fn refused_total(&self) -> u32 {
        self.refused.iter().sum()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        CANONICAL_MANIFEST_BYTES, DriverManifest, InitStep, SHA256_BYTES, authorize_native_driver,
        sha256,
    };
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const HARDWARE: PciIdentity = PciIdentity {
        vendor_id: 0x1b36,
        device_id: 0x0010,
        subsystem_vendor_id: 0x1af4,
        subsystem_device_id: 0x1100,
        revision: 2,
        class: 1,
        subclass: 8,
        programming_interface: 2,
    };
    const LOCATION: PciLocation = PciLocation {
        segment: 0,
        bus: 0,
        device: 3,
        function: 0,
    };
    const CANDIDATE: Candidate = Candidate {
        location: LOCATION,
        hardware: HARDWARE,
    };
    const IMAGE: &[u8] = b"test-only native nvme driver image";
    const RESOURCES: [HardwareResource; 3] = [
        HardwareResource::Memory {
            base: 0xfebf_0000,
            length: 0x4000,
        },
        HardwareResource::Interrupt { vector: 0x55 },
        HardwareResource::DmaDomain {
            segment: 0,
            domain: 1,
        },
    ];

    /// Test-only signer from a fixed seed. Never a production key.
    struct Signed {
        driver: TrustedDriver,
        bytes: [u8; CANONICAL_MANIFEST_BYTES],
        signature: [u8; 64],
        key: TrustedSigningKey,
    }

    impl Signed {
        fn new(sequence: u64) -> Self {
            let signer = SigningKey::from_bytes(&[91; 32]);
            let mut manifest = DriverManifest {
                driver_id: 11,
                abi_version: LOADER_ABI,
                signing_key_id: 3,
                release_sequence: sequence,
                hardware: HARDWARE,
                image_sha256: sha256(IMAGE),
                manifest_sha256: [0; SHA256_BYTES],
            };
            let bytes = manifest.canonical_bytes();
            manifest.manifest_sha256 = sha256(&bytes);
            Self {
                driver: TrustedDriver {
                    manifest,
                    pinned_manifest_sha256: manifest.manifest_sha256,
                },
                bytes,
                signature: signer.sign(&bytes).to_bytes(),
                key: TrustedSigningKey {
                    key_id: 3,
                    public_key: signer.verifying_key().to_bytes(),
                },
            }
        }

        fn package(&self) -> DriverPackage<'_> {
            DriverPackage {
                manifest: &self.driver.manifest,
                manifest_bytes: &self.bytes,
                image_bytes: IMAGE,
                signature: &self.signature,
            }
        }

        fn registries(&self) -> Registries<'_> {
            Registries::for_test(
                core::slice::from_ref(&self.driver),
                core::slice::from_ref(&self.key),
            )
        }
    }

    const PROOF_UNIT: u64 = 0xfec1_0000;

    /// One of the five gate tokens a DMA proof bundle needs.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Gate {
        Tables,
        Units,
        InterruptRemap,
        Group,
        Mappings,
    }

    /// A bundle for the domain `lease` holds, with `missing` left
    /// incomplete. Test fixtures only: production has no proof producer.
    fn bundle<const N: usize>(
        ledger: &ResourceLedger<N>,
        lease: ResourceLease,
        missing: Option<Gate>,
    ) -> Option<DmaProofBundle> {
        use super::super::dma_proof::{
            GroupIsolationProof, InterruptRemapProof, MappingsValidated, TablesValidated,
            UnitEnableProof,
        };
        let done = |gate| if missing == Some(gate) { 0 } else { 1 };
        DmaProofBundle::collect(
            ledger,
            lease,
            TablesValidated::validate(done(Gate::Tables), 1).ok()?,
            UnitEnableProof::validate(done(Gate::Units), 1).ok()?,
            InterruptRemapProof::validate(done(Gate::InterruptRemap), 1).ok()?,
            GroupIsolationProof::validate(lease.owner().segment, PROOF_UNIT, done(Gate::Group), 1)
                .ok()?,
            MappingsValidated::validate(done(Gate::Mappings), 1).ok()?,
        )
        .ok()
    }

    /// A proof source that measures one function. It mints a bundle for
    /// the domain the admission claimed, or hands back `substitute`.
    struct Proof {
        measured: PciLocation,
        missing: Option<Gate>,
        substitute: Option<DmaProofBundle>,
        collected: u32,
    }

    impl Proof {
        fn of(measured: PciLocation) -> Self {
            Self { measured, missing: None, substitute: None, collected: 0 }
        }
    }

    impl DmaProofSource for Proof {
        fn measures(&self, location: PciLocation) -> bool {
            location == self.measured
        }

        fn collect<const N: usize>(
            &mut self,
            ledger: &ResourceLedger<N>,
            domain_lease: ResourceLease,
        ) -> Option<DmaProofBundle> {
            self.collected += 1;
            if let Some(substitute) = self.substitute {
                return Some(substitute);
            }
            bundle(ledger, domain_lease, self.missing)
        }
    }

    fn proof() -> Proof {
        Proof::of(LOCATION)
    }

    fn request<'a, 'q>(
        package: Option<DriverPackage<'a>>,
        resources: &'q [HardwareResource],
    ) -> AdmissionRequest<'a, 'q> {
        AdmissionRequest {
            candidate: CANDIDATE,
            loader_abi: LOADER_ABI,
            package,
            resources,
        }
    }

    /// An in-memory provisioned store that counts writes and commits.
    #[derive(Default)]
    struct Store {
        anchor: Option<ReleaseAnchor>,
        slots: [Option<[u8; RECORD_BYTES]>; 2],
        writes: u32,
        commits: u32,
    }

    impl Store {
        fn provisioned() -> Self {
            Self {
                anchor: Some(ReleaseAnchor::PROVISIONED_EMPTY),
                ..Self::default()
            }
        }
    }

    impl DriverReleaseStore for Store {
        fn read_anchor(&mut self, _driver_id: u32) -> Result<ReleaseAnchor, DriverError> {
            self.anchor.ok_or(DriverError::RollbackUnverified)
        }

        fn read_slot(
            &mut self,
            _driver_id: u32,
            slot: usize,
        ) -> Result<[u8; RECORD_BYTES], DriverError> {
            self.slots[slot].ok_or(DriverError::RollbackUnverified)
        }

        fn write_slot_durable(
            &mut self,
            _driver_id: u32,
            slot: usize,
            bytes: &[u8; RECORD_BYTES],
        ) -> Result<(), DriverError> {
            self.writes += 1;
            self.slots[slot] = Some(*bytes);
            Ok(())
        }

        fn commit_anchor(
            &mut self,
            _driver_id: u32,
            old: ReleaseAnchor,
            new: ReleaseAnchor,
        ) -> Result<(), DriverError> {
            if self.anchor != Some(old) {
                return Err(DriverError::RollbackUnverified);
            }
            self.commits += 1;
            self.anchor = Some(new);
            Ok(())
        }
    }

    fn refused<T>(outcome: Result<T, Refusal>) -> Refusal {
        match outcome {
            Ok(_) => panic!("admission unexpectedly succeeded"),
            Err(refusal) => refusal,
        }
    }

    /// A ledger with nothing claimed accepts every test resource again.
    fn assert_ledger_empty(ledger: &mut ResourceLedger<8>) {
        let mut leases = [None; MAX_RESOURCES];
        for (slot, resource) in leases.iter_mut().zip(RESOURCES) {
            *slot = Some(
                ledger
                    .claim(LOCATION, resource)
                    .expect("resource left claimed"),
            );
        }
        release_all(ledger, &leases).unwrap();
    }

    #[test]
    fn production_refuses_every_function_at_the_registry() {
        let registries = Registries::production();
        assert_eq!((registries.driver_count(), registries.key_count()), (0, 0));
        let mut ledger = ResourceLedger::<8>::new();
        for hardware in [
            HARDWARE,
            PciIdentity {
                vendor_id: 0x1234,
                device_id: 0x1111,
                ..HARDWARE
            },
        ] {
            let refusal = refused(admit_discovered(
                Candidate {
                    hardware,
                    ..CANDIDATE
                },
                &mut ledger,
            ));
            assert_eq!(
                refusal,
                Refusal {
                    stage: AdmissionStage::Registry,
                    error: DriverError::NotTrusted
                }
            );
        }
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn a_complete_test_admission_authorizes_and_owns_its_resources() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let mut admission = admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("admission");
        assert_eq!(admission.candidate(), CANDIDATE);
        assert_eq!(admission.package().manifest().release_sequence, 4);
        assert_eq!(admission.package().image(), IMAGE);
        assert_eq!(admission.lease_count(), 3);
        assert_eq!((store.writes, store.commits), (1, 1));
        assert_eq!(
            admission
                .transaction()
                .record_applied(InitStep::InterruptsMasked),
            Ok(())
        );
        assert_eq!(
            ledger.claim(LOCATION, RESOURCES[1]),
            Err(DriverError::ResourceConflict),
            "the admitted function owns its vector",
        );
        admission.withdraw(&mut ledger).unwrap();
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn each_stage_refuses_with_its_own_reason() {
        let signed = Signed::new(4);
        let registries = signed.registries();

        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let other = Candidate {
            hardware: PciIdentity {
                revision: 3,
                ..HARDWARE
            },
            ..CANDIDATE
        };
        let refusal = refused(admit(
            &registries,
            AdmissionRequest {
                candidate: other,
                ..request(Some(signed.package()), &RESOURCES)
            },
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Registry,
                error: DriverError::NotTrusted
            }
        );

        let refusal = refused(admit(
            &registries,
            request(None, &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Package,
                error: DriverError::NotTrusted
            }
        );

        let refusal = refused(admit(
            &registries,
            AdmissionRequest {
                loader_abi: LOADER_ABI + 1,
                ..request(Some(signed.package()), &RESOURCES)
            },
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Abi,
                error: DriverError::IncompatibleAbi
            }
        );

        let tampered = DriverPackage {
            image_bytes: b"test-only native nvme driver imagE",
            ..signed.package()
        };
        let refusal = refused(admit(
            &registries,
            request(Some(tampered), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Integrity,
                error: DriverError::ImageIntegrityMismatch
            }
        );

        let mut forged = signed.signature;
        forged[5] ^= 1;
        let forged_package = DriverPackage {
            signature: &forged,
            ..signed.package()
        };
        let refusal = refused(admit(
            &registries,
            request(Some(forged_package), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Signature,
                error: DriverError::SignatureUnverified
            }
        );

        let no_keys = Registries::for_test(core::slice::from_ref(&signed.driver), &[]);
        let refusal = refused(admit(
            &no_keys,
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Signature,
                error: DriverError::SignatureUnverified
            }
        );

        let refusal = refused(admit(
            &registries,
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut NoDmaProof,
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Isolation,
                error: DriverError::IsolationUnavailable
            }
        );

        let refusal = refused(admit(
            &registries,
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut UnprovisionedReleaseStore,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Release,
                error: DriverError::RollbackUnverified
            }
        );

        assert_eq!(
            (store.writes, store.commits),
            (0, 0),
            "no refusal touched the release floor"
        );
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn every_missing_isolation_property_is_refused_before_the_floor_moves() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        for gate in [Gate::Tables, Gate::Units, Gate::InterruptRemap, Gate::Group, Gate::Mappings] {
            let mut partial = Proof { missing: Some(gate), ..proof() };
            let refusal = refused(admit(
                &signed.registries(),
                request(Some(signed.package()), &RESOURCES),
                &mut ledger,
                &mut store,
                &mut partial,
            ));
            assert_eq!(
                refusal,
                Refusal { stage: AdmissionStage::Isolation, error: DriverError::IsolationUnavailable },
                "{gate:?}"
            );
            assert_eq!(partial.collected, 1, "{gate:?} was asked for after the claims");
            assert_ledger_empty(&mut ledger);
        }
        assert_eq!((store.writes, store.commits), (0, 0));
    }

    #[test]
    fn a_proof_that_does_not_speak_for_this_claim_is_refused_before_the_floor_moves() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let neighbour = PciLocation { device: 5, ..LOCATION };
        let other_domain = HardwareResource::DmaDomain { segment: 0, domain: 2 };

        // Measured for a neighbour's domain on the same ledger.
        let neighbours = ledger.claim(neighbour, other_domain).unwrap();
        let for_neighbour = bundle(&ledger, neighbours, None).unwrap();
        // Measured on another ledger instance for the same domain.
        let mut elsewhere = ResourceLedger::<8>::new();
        let foreign = elsewhere.claim(LOCATION, RESOURCES[2]).unwrap();
        let on_another_ledger = bundle(&elsewhere, foreign, None).unwrap();
        // Measured for this function's own earlier hold on the domain.
        let earlier = ledger.claim(LOCATION, RESOURCES[2]).unwrap();
        let stale = bundle(&ledger, earlier, None).unwrap();
        ledger.release(earlier).unwrap();
        // A function never holds a second domain to be measured for: the
        // ledger refuses it, so the admission's domain is the only one.
        let own = ledger.claim(LOCATION, RESOURCES[2]).unwrap();
        let second = HardwareResource::DmaDomain { segment: 0, domain: 3 };
        assert_eq!(ledger.claim(LOCATION, second), Err(DriverError::ResourceConflict));
        ledger.release(own).unwrap();

        for substitute in [for_neighbour, on_another_ledger, stale] {
            let mut source = Proof { substitute: Some(substitute), ..proof() };
            let refusal = refused(admit(
                &signed.registries(),
                request(Some(signed.package()), &RESOURCES),
                &mut ledger,
                &mut store,
                &mut source,
            ));
            assert_eq!(
                refusal,
                Refusal { stage: AdmissionStage::Isolation, error: DriverError::IsolationUnavailable }
            );
            assert_ledger_empty(&mut ledger);
        }
        assert_eq!((store.writes, store.commits), (0, 0));
        ledger.release(neighbours).unwrap();
        elsewhere.release(foreign).unwrap();
    }

    #[test]
    fn resource_requests_need_exactly_one_domain_in_the_functions_segment() {
        let signed = Signed::new(4);
        let memory = RESOURCES[0];
        let domain = RESOURCES[2];
        let other_domain = HardwareResource::DmaDomain {
            segment: 0,
            domain: 2,
        };
        let foreign_segment = HardwareResource::DmaDomain {
            segment: 1,
            domain: 1,
        };
        let too_many = [memory; MAX_RESOURCES + 1];
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        for resources in [
            &[][..],
            &[memory][..],
            &[memory, domain, other_domain][..],
            &[memory, foreign_segment][..],
            &too_many[..],
        ] {
            let refusal = refused(admit(
                &signed.registries(),
                request(Some(signed.package()), resources),
                &mut ledger,
                &mut store,
                &mut proof(),
            ));
            assert_eq!(
                refusal,
                Refusal {
                    stage: AdmissionStage::Resources,
                    error: DriverError::InvalidResource
                }
            );
        }
        assert_eq!((store.writes, store.commits), (0, 0));
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn a_resource_conflict_releases_every_earlier_claim_and_keeps_the_floor() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let owner = PciLocation {
            device: 4,
            ..LOCATION
        };
        let held = ledger
            .claim(owner, HardwareResource::Interrupt { vector: 0x55 })
            .unwrap();
        let mut store = Store::provisioned();
        let refusal = refused(admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Resources,
                error: DriverError::ResourceConflict
            }
        );
        assert_eq!((store.writes, store.commits), (0, 0));
        // The memory window claimed before the conflict was given back.
        let memory = ledger
            .claim(owner, RESOURCES[0])
            .expect("memory window released");
        ledger.release(memory).unwrap();
        ledger.release(held).unwrap();
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn a_full_ledger_is_refused_without_leaking_claims() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<2>::new();
        let mut store = Store::provisioned();
        let refusal = refused(admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Resources,
                error: DriverError::ResourceTableFull
            }
        );
        let first = ledger
            .claim(LOCATION, RESOURCES[0])
            .expect("first slot free");
        let second = ledger
            .claim(LOCATION, RESOURCES[1])
            .expect("second slot free");
        ledger.release(second).unwrap();
        ledger.release(first).unwrap();
        assert_eq!((store.writes, store.commits), (0, 0));
    }

    #[test]
    fn a_rolled_back_release_is_refused_and_returns_its_resources() {
        let newer = Signed::new(5);
        let older = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let admission = admit(
            &newer.registries(),
            request(Some(newer.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("newer release admitted");
        admission.withdraw(&mut ledger).unwrap();
        assert_eq!(store.commits, 1);

        let refusal = refused(admit(
            &older.registries(),
            request(Some(older.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Release,
                error: DriverError::RollbackUnverified
            }
        );
        assert_eq!(store.commits, 1, "the floor did not move back");
        assert_ledger_empty(&mut ledger);

        let again = admit(
            &newer.registries(),
            request(Some(newer.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("the same release is admitted again without a new commit");
        assert_eq!(store.commits, 1);
        again.withdraw(&mut ledger).unwrap();
    }

    #[test]
    fn two_functions_cannot_both_own_one_domain() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let first = admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("first function admitted");
        let twin = Candidate {
            location: PciLocation {
                device: 5,
                ..LOCATION
            },
            ..CANDIDATE
        };
        let shared_domain = [HardwareResource::DmaDomain {
            segment: 0,
            domain: 1,
        }];
        let refusal = refused(admit(
            &signed.registries(),
            AdmissionRequest {
                candidate: twin,
                ..request(Some(signed.package()), &shared_domain)
            },
            &mut ledger,
            &mut store,
            &mut Proof::of(twin.location),
        ));
        assert_eq!(
            refusal,
            Refusal {
                stage: AdmissionStage::Resources,
                error: DriverError::ResourceConflict
            }
        );
        first.withdraw(&mut ledger).unwrap();
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn a_ledger_with_the_same_claim_history_cannot_lend_its_proof() {
        let signed = Signed::new(4);
        // The twin ledger claims what the admission will, in the same
        // order, so its domain lease has the same slot, owner and
        // generation. Only the ledger instance tells the two apart.
        let mut twin = ResourceLedger::<8>::new();
        let mut twin_leases = [None; MAX_RESOURCES];
        for (slot, resource) in twin_leases.iter_mut().zip(RESOURCES) {
            *slot = Some(twin.claim(LOCATION, resource).unwrap());
        }
        let lent = bundle(&twin, twin_leases[2].unwrap(), None).unwrap();

        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let mut source = Proof { substitute: Some(lent), ..proof() };
        let refusal = refused(admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut source,
        ));
        assert_eq!(
            refusal,
            Refusal { stage: AdmissionStage::Isolation, error: DriverError::IsolationUnavailable }
        );
        assert_ledger_empty(&mut ledger);
        assert_eq!((store.writes, store.commits), (0, 0));
        release_all(&mut twin, &twin_leases).unwrap();
    }

    #[test]
    fn evidence_measured_for_another_function_is_refused_before_anything_changes() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let neighbour = PciLocation { device: 5, ..LOCATION };
        for measured in [neighbour, PciLocation { segment: 1, ..LOCATION }] {
            let mut source = Proof::of(measured);
            let refusal = refused(admit(
                &signed.registries(),
                request(Some(signed.package()), &RESOURCES),
                &mut ledger,
                &mut store,
                &mut source,
            ));
            assert_eq!(
                refusal,
                Refusal { stage: AdmissionStage::Isolation, error: DriverError::IsolationUnavailable }
            );
            assert_eq!(source.collected, 0, "nothing was claimed to measure");
        }
        // Nothing was claimed and the release floor never moved.
        assert_ledger_empty(&mut ledger);
        assert_eq!((store.writes, store.commits), (0, 0));
        // The same request with a source for this function is admitted.
        admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("evidence for the candidate itself");
    }

    #[test]
    fn the_admission_is_the_canonical_gates_sealed_record() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let admitted = admit(
            &signed.registries(),
            request(Some(signed.package()), &RESOURCES),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("admission");
        let sealed = admitted.admission();
        assert_eq!(sealed.location(), LOCATION);
        assert_eq!(sealed.hardware(), HARDWARE);
        assert_eq!(sealed.driver().driver_id(), 11);
        assert_eq!(sealed.driver().release_sequence(), 4);
        assert_eq!(sealed.driver().abi_version(), LOADER_ABI);
        assert_eq!(sealed.dma_domain(), 1);
        assert_eq!(sealed.dma_unit(), PROOF_UNIT);
        assert_eq!(sealed.release_generation(), 1);
        assert_eq!(authorize_native_driver(sealed.evidence()), Ok(()));
        admitted.withdraw(&mut ledger).unwrap();
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn an_ineligible_or_ambiguous_registry_never_selects() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let twice = [signed.driver, signed.driver];
        let unpinned = TrustedDriver { pinned_manifest_sha256: [7; SHA256_BYTES], ..signed.driver };
        let keys = core::slice::from_ref(&signed.key);
        for drivers in [&twice[..], core::slice::from_ref(&unpinned)] {
            let refusal = refused(admit(
                &Registries::for_test(drivers, keys),
                request(Some(signed.package()), &RESOURCES),
                &mut ledger,
                &mut store,
                &mut proof(),
            ));
            assert_eq!(
                refusal,
                Refusal { stage: AdmissionStage::Registry, error: DriverError::NotTrusted }
            );
        }
        assert_ledger_empty(&mut ledger);
        assert_eq!((store.writes, store.commits), (0, 0));
    }

    #[test]
    fn quiesced_group_peers_are_given_back_after_the_domain() {
        let signed = Signed::new(4);
        let peer = PciLocation { function: 1, ..LOCATION };
        let quiesced = HardwareResource::QuiescedFunction {
            segment: peer.segment,
            bus: peer.bus,
            device: peer.device,
            function: peer.function,
        };
        // The domain comes before the peer, so a plain reverse release
        // would try the peer while the domain is still held.
        let resources = [RESOURCES[0], RESOURCES[2], quiesced];
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let mut partial = Proof { missing: Some(Gate::Group), ..proof() };
        let refusal = refused(admit(
            &signed.registries(),
            request(Some(signed.package()), &resources),
            &mut ledger,
            &mut store,
            &mut partial,
        ));
        assert_eq!(
            refusal,
            Refusal { stage: AdmissionStage::Isolation, error: DriverError::IsolationUnavailable }
        );
        let peer_claim = ledger.claim(peer, RESOURCES[1]).expect("the peer is free again");
        ledger.release(peer_claim).unwrap();
        assert_ledger_empty(&mut ledger);

        let admitted = admit(
            &signed.registries(),
            request(Some(signed.package()), &resources),
            &mut ledger,
            &mut store,
            &mut proof(),
        )
        .expect("admission with a quiesced peer");
        assert_eq!(admitted.lease_count(), 3);
        admitted.withdraw(&mut ledger).expect("withdraw gives back the peer too");
        let peer_claim = ledger.claim(peer, RESOURCES[1]).expect("the peer is free again");
        ledger.release(peer_claim).unwrap();
        assert_ledger_empty(&mut ledger);
    }

    #[test]
    fn a_function_outside_the_pci_address_space_is_refused_before_any_claim() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        for location in [PciLocation { device: 32, ..LOCATION }, PciLocation { function: 8, ..LOCATION }] {
            let mut source = Proof::of(location);
            let refusal = refused(admit(
                &signed.registries(),
                AdmissionRequest {
                    candidate: Candidate { location, ..CANDIDATE },
                    ..request(Some(signed.package()), &RESOURCES)
                },
                &mut ledger,
                &mut store,
                &mut source,
            ));
            assert_eq!(
                refusal,
                Refusal { stage: AdmissionStage::Resources, error: DriverError::InvalidResource }
            );
            assert_eq!(source.collected, 0);
        }
        assert_ledger_empty(&mut ledger);
        assert_eq!((store.writes, store.commits), (0, 0));
    }

    #[test]
    fn the_tally_counts_each_refusal_by_stage() {
        let mut tally = AdmissionTally::default();
        let mut ledger = ResourceLedger::<8>::new();
        for _ in 0..3 {
            tally.record(&admit_discovered(CANDIDATE, &mut ledger));
        }
        tally.record::<()>(&Err(Refusal {
            stage: AdmissionStage::Release,
            error: DriverError::RollbackUnverified,
        }));
        tally.record::<()>(&Ok(()));
        assert_eq!(tally.functions, 5);
        assert_eq!(tally.bound, 1);
        assert_eq!(tally.refused_total(), 4);
        assert_eq!(tally.refused[AdmissionStage::Registry.index()], 3);
        assert_eq!(tally.refused[AdmissionStage::Release.index()], 1);
        let names: [&str; 8] = AdmissionStage::ALL.map(AdmissionStage::name);
        assert_eq!(
            names,
            [
                "registry",
                "package",
                "abi",
                "integrity",
                "signature",
                "isolation",
                "resources",
                "release"
            ]
        );
        for (index, stage) in AdmissionStage::ALL.iter().enumerate() {
            assert_eq!(stage.index(), index);
        }
    }
}
