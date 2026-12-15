//! Automatic driver admission: the single path that can turn a discovered PCI
//! function into an authorized native-driver initialization.
//!
//! The pipeline runs every check on real inputs in a fixed order:
//!
//! 1. exact registry match for the full PCI identity;
//! 2. a package for that function is present;
//! 3. loader ABI, package integrity and the manifest signature;
//! 4. DMA isolation for the function;
//! 5. exclusive ownership of every requested resource, all or nothing;
//! 6. the durable release floor, which may advance irreversibly.
//!
//! `AuthorizationEvidence` is assembled only here, after each check has
//! passed, so no caller can claim evidence it did not produce. The checks
//! that change nothing run first. The irreversible release-floor step runs
//! last, so a refusal for isolation or resources never moves the floor.
//!
//! With the production registries empty, every function is refused at the
//! registry stage and nothing is bound. Production also has no package
//! source, no provisioned release store and no live DMA isolation evidence,
//! so each of those stages refuses on its own as well.

use super::driver_release::{DriverReleaseStore, RECORD_BYTES, ReleaseAnchor};
use super::{
    AuthorizationEvidence, DmaIsolationEvidence, DriverError, DriverInitTransaction, DriverPackage,
    HardwareResource, PciIdentity, PciLocation, ResourceLease, ResourceLedger, TrustedDriver,
    TrustedSigningKey, VerifiedDriverPackage, authorize_native_driver, find_trusted_driver,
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
    #[cfg_attr(not(test), allow(dead_code))]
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

/// Everything the caller presents for one function.
pub struct AdmissionRequest<'a, 'q> {
    pub candidate: Candidate,
    pub loader_abi: u16,
    pub package: Option<DriverPackage<'a>>,
    pub resources: &'q [HardwareResource],
    pub dma: DmaIsolationEvidence,
}

/// A function that passed every stage: its verified package, the leases it
/// owns and an authorized initialization journal. The kernel has no driver
/// loader that consumes an admission yet, so only tests read these today.
#[cfg_attr(not(test), allow(dead_code))]
pub struct Admission<'a> {
    candidate: Candidate,
    package: VerifiedDriverPackage<'a>,
    leases: [Option<ResourceLease>; MAX_RESOURCES],
    transaction: DriverInitTransaction,
}

#[cfg_attr(not(test), allow(dead_code))]
impl<'a> Admission<'a> {
    pub const fn candidate(&self) -> Candidate {
        self.candidate
    }

    pub const fn package(&self) -> &VerifiedDriverPackage<'a> {
        &self.package
    }

    pub fn lease_count(&self) -> usize {
        self.leases.iter().flatten().count()
    }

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

fn release_all<const N: usize>(
    ledger: &mut ResourceLedger<N>,
    leases: &[Option<ResourceLease>; MAX_RESOURCES],
) -> Result<(), DriverError> {
    let mut outcome = Ok(());
    for lease in leases.iter().rev().flatten() {
        if let Err(error) = ledger.release(*lease) {
            outcome = Err(error);
        }
    }
    outcome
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
/// segment, and at most `MAX_RESOURCES` resources in total.
fn check_resource_request(
    location: PciLocation,
    resources: &[HardwareResource],
) -> Result<(), DriverError> {
    if resources.is_empty() || resources.len() > MAX_RESOURCES {
        return Err(DriverError::InvalidResource);
    }
    let mut domains = resources
        .iter()
        .filter(|resource| matches!(resource, HardwareResource::DmaDomain { .. }));
    match (domains.next(), domains.next()) {
        (Some(HardwareResource::DmaDomain { segment, .. }), None)
            if *segment == location.segment =>
        {
            Ok(())
        }
        _ => Err(DriverError::InvalidResource),
    }
}

/// Run the whole admission pipeline for one function.
pub fn admit<'a, const N: usize>(
    registries: &Registries<'_>,
    request: AdmissionRequest<'a, '_>,
    ledger: &mut ResourceLedger<N>,
    store: &mut impl DriverReleaseStore,
) -> Result<Admission<'a>, Refusal> {
    let candidate = request.candidate;
    if let Err(error) = find_trusted_driver(registries.drivers, candidate.hardware) {
        return refuse(AdmissionStage::Registry, error);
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
    if !request.dma.permits_dma_for(candidate.location) {
        return refuse(AdmissionStage::Isolation, DriverError::IsolationUnavailable);
    }
    if let Err(error) = check_resource_request(candidate.location, request.resources) {
        return refuse(AdmissionStage::Resources, error);
    }

    let mut leases = [None; MAX_RESOURCES];
    for (slot, resource) in leases.iter_mut().zip(request.resources) {
        match ledger.claim(candidate.location, *resource) {
            Ok(lease) => *slot = Some(lease),
            Err(error) => {
                let error = release_all(ledger, &leases).err().unwrap_or(error);
                return refuse(AdmissionStage::Resources, error);
            }
        }
    }

    if let Err(error) = verified.authorize_release(store) {
        let error = release_all(ledger, &leases).err().unwrap_or(error);
        return refuse(AdmissionStage::Release, error);
    }

    let evidence = AuthorizationEvidence {
        exact_registry_match: true,
        manifest_integrity_verified: true,
        manifest_signature_verified: true,
        release_sequence_verified: true,
        exclusive_resources_owned: true,
        dma: request.dma,
    };
    if let Err(error) = authorize_native_driver(evidence) {
        let error = release_all(ledger, &leases).err().unwrap_or(error);
        return refuse(AdmissionStage::Isolation, error);
    }
    Ok(Admission {
        candidate,
        package: verified,
        leases,
        transaction: DriverInitTransaction::new(evidence),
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
/// no live DMA isolation evidence.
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
            dma: DmaIsolationEvidence::denies_all(),
        },
        ledger,
        &mut UnprovisionedReleaseStore,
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
    use super::super::{CANONICAL_MANIFEST_BYTES, DriverManifest, InitStep, SHA256_BYTES, sha256};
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

    fn isolated() -> DmaIsolationEvidence {
        isolated_for(CANDIDATE.location)
    }

    fn isolated_for(location: PciLocation) -> DmaIsolationEvidence {
        DmaIsolationEvidence {
            remapping_table_valid: true,
            iommu_unit_enabled: true,
            interrupt_remapping_enabled: true,
            device_group_isolated: true,
            device_domain_attached: true,
            mappings_validated: true,
            subject: Some(location),
        }
    }

    fn request<'a, 'q>(
        package: Option<DriverPackage<'a>>,
        resources: &'q [HardwareResource],
        dma: DmaIsolationEvidence,
    ) -> AdmissionRequest<'a, 'q> {
        AdmissionRequest {
            candidate: CANDIDATE,
            loader_abi: LOADER_ABI,
            package,
            resources,
            dma,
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
            request(Some(signed.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
                ..request(Some(signed.package()), &RESOURCES, isolated())
            },
            &mut ledger,
            &mut store,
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
            request(None, &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
                ..request(Some(signed.package()), &RESOURCES, isolated())
            },
            &mut ledger,
            &mut store,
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
            request(Some(tampered), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(Some(forged_package), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(Some(signed.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(
                Some(signed.package()),
                &RESOURCES,
                DmaIsolationEvidence::denies_all(),
            ),
            &mut ledger,
            &mut store,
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
            request(Some(signed.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut UnprovisionedReleaseStore,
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
    fn every_missing_isolation_property_is_refused_before_any_state_changes() {
        let signed = Signed::new(4);
        let full = isolated();
        let partials = [
            DmaIsolationEvidence {
                remapping_table_valid: false,
                ..full
            },
            DmaIsolationEvidence {
                iommu_unit_enabled: false,
                ..full
            },
            DmaIsolationEvidence {
                interrupt_remapping_enabled: false,
                ..full
            },
            DmaIsolationEvidence {
                device_group_isolated: false,
                ..full
            },
            DmaIsolationEvidence {
                device_domain_attached: false,
                ..full
            },
            DmaIsolationEvidence {
                mappings_validated: false,
                ..full
            },
        ];
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        for dma in partials {
            let refusal = refused(admit(
                &signed.registries(),
                request(Some(signed.package()), &RESOURCES, dma),
                &mut ledger,
                &mut store,
            ));
            assert_eq!(refusal.stage, AdmissionStage::Isolation);
        }
        assert_eq!((store.writes, store.commits), (0, 0));
        assert_ledger_empty(&mut ledger);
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
                request(Some(signed.package()), resources, isolated()),
                &mut ledger,
                &mut store,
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
            request(Some(signed.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(Some(signed.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(Some(newer.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
        )
        .expect("newer release admitted");
        admission.withdraw(&mut ledger).unwrap();
        assert_eq!(store.commits, 1);

        let refusal = refused(admit(
            &older.registries(),
            request(Some(older.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(Some(newer.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
            request(Some(signed.package()), &RESOURCES, isolated()),
            &mut ledger,
            &mut store,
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
                ..request(Some(signed.package()), &shared_domain, isolated_for(twin.location))
            },
            &mut ledger,
            &mut store,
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
    fn evidence_measured_for_another_function_is_refused_before_anything_changes() {
        let signed = Signed::new(4);
        let mut ledger = ResourceLedger::<8>::new();
        let mut store = Store::provisioned();
        let neighbour = PciLocation { device: 5, ..LOCATION };
        for dma in [isolated_for(neighbour), isolated_for(PciLocation { segment: 1, ..LOCATION })] {
            let refusal = refused(admit(
                &signed.registries(),
                request(Some(signed.package()), &RESOURCES, dma),
                &mut ledger,
                &mut store,
            ));
            assert_eq!(
                refusal,
                Refusal { stage: AdmissionStage::Isolation, error: DriverError::IsolationUnavailable }
            );
        }
        // Nothing was claimed and the release floor never moved.
        assert_ledger_empty(&mut ledger);
        assert_eq!((store.writes, store.commits), (0, 0));
        // The same request with evidence for this function is admitted.
        admit(&signed.registries(), request(Some(signed.package()), &RESOURCES, isolated()), &mut ledger, &mut store)
            .expect("evidence for the candidate itself");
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
