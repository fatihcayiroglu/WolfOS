//! Durable release authorization for packages that passed signature verification.

use super::{DriverError, SHA256_BYTES, VerifiedDriverPackage};
use sha2::{Digest, Sha256};

pub(crate) const RECORD_BYTES: usize = 52;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReleaseAnchor {
    pub(crate) generation: u64,
    pub(crate) digest: [u8; SHA256_BYTES],
}

impl ReleaseAnchor {
    pub(crate) const PROVISIONED_EMPTY: Self = Self {
        generation: 0,
        digest: [0; SHA256_BYTES],
    };

    fn slot(self) -> usize {
        (self.generation % 2) as usize
    }
}

/// Kernel storage providers must serialize writers for each driver and
/// authenticate the driver ID, generation and digest as one non-replayable
/// anchor. A missing or unreadable anchor is an error. Only explicit platform
/// provisioning may create the empty anchor.
///
/// A successful slot write must survive power loss. Commit atomically compares
/// the current anchor and advances to the exact new anchor, preserving either
/// the entire old or entire new anchor on interruption. Authorization and
/// activation must be serialized with every other update of the same driver.
pub(crate) trait DriverReleaseStore {
    fn read_anchor(&mut self, driver_id: u32) -> Result<ReleaseAnchor, DriverError>;
    fn read_slot(&mut self, driver_id: u32, slot: usize)
    -> Result<[u8; RECORD_BYTES], DriverError>;
    fn write_slot_durable(
        &mut self,
        driver_id: u32,
        slot: usize,
        bytes: &[u8; RECORD_BYTES],
    ) -> Result<(), DriverError>;
    fn commit_anchor(
        &mut self,
        driver_id: u32,
        old: ReleaseAnchor,
        new: ReleaseAnchor,
    ) -> Result<(), DriverError>;
}

struct ReleaseRecord {
    driver_id: u32,
    sequence: u64,
    generation: u64,
    manifest_digest: [u8; SHA256_BYTES],
}

impl ReleaseRecord {
    fn encode(&self) -> [u8; RECORD_BYTES] {
        let mut bytes = [0; RECORD_BYTES];
        bytes[..4].copy_from_slice(&self.driver_id.to_le_bytes());
        bytes[4..12].copy_from_slice(&self.sequence.to_le_bytes());
        bytes[12..20].copy_from_slice(&self.generation.to_le_bytes());
        bytes[20..].copy_from_slice(&self.manifest_digest);
        bytes
    }

    fn decode(bytes: [u8; RECORD_BYTES]) -> Self {
        let (driver_id, bytes) = bytes.split_at(4);
        let (sequence, bytes) = bytes.split_at(8);
        let (generation, manifest_digest) = bytes.split_at(8);
        Self {
            driver_id: u32::from_le_bytes(driver_id.try_into().unwrap()),
            sequence: u64::from_le_bytes(sequence.try_into().unwrap()),
            generation: u64::from_le_bytes(generation.try_into().unwrap()),
            manifest_digest: manifest_digest.try_into().unwrap(),
        }
    }
}

fn digest(bytes: &[u8; RECORD_BYTES]) -> [u8; SHA256_BYTES] {
    let mut hasher = Sha256::new();
    hasher.update(b"WolfOS driver release record v1");
    hasher.update(bytes);
    hasher.finalize().into()
}

/// Typed proof that the authenticated release anchor was checked (and, for
/// a new sequence, advanced) for one exact package. Fields are private:
/// the only constructor is
/// [`VerifiedDriverPackage::authorize_release_token`], so authorization in
/// the parent module consumes this token instead of a caller-asserted
/// `release_sequence_verified` boolean. The token binds driver ID,
/// release sequence and manifest digest to the package it was minted for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReleaseAuthorization {
    driver_id: u32,
    release_sequence: u64,
    manifest_digest: [u8; SHA256_BYTES],
    /// Anchor generation at mint time. Authorization re-reads the anchor
    /// and refuses tokens once the floor has advanced past this
    /// generation, so a retained token cannot replay after a newer
    /// release supersedes it within the same boot.
    generation: u64,
}

impl ReleaseAuthorization {
    /// True only for the exact manifest this token was minted for.
    pub(crate) const fn matches(
        &self,
        manifest: &super::DriverManifest,
    ) -> bool {
        self.driver_id == manifest.driver_id
            && self.release_sequence == manifest.release_sequence
            && self.manifest_sha256_is(&manifest.manifest_sha256)
    }

    const fn manifest_sha256_is(&self, digest: &[u8; SHA256_BYTES]) -> bool {
        let mut index = 0;
        let mut equal = true;
        while index < SHA256_BYTES {
            if self.manifest_digest[index] != digest[index] {
                equal = false;
            }
            index += 1;
        }
        equal
    }

    #[cfg(test)]
    pub(crate) const fn driver_id(&self) -> u32 {
        self.driver_id
    }

    #[cfg(test)]
    pub(crate) const fn release_sequence(&self) -> u64 {
        self.release_sequence
    }

    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }
}

impl VerifiedDriverPackage<'_> {
    /// Check or advance the authenticated release floor and mint the
    /// typed [`ReleaseAuthorization`] token for this exact package.
    pub(crate) fn authorize_release_token(
        &self,
        store: &mut impl DriverReleaseStore,
    ) -> Result<ReleaseAuthorization, DriverError> {
        self.authorize_release(store)?;
        let manifest = self.manifest();
        let generation = store.read_anchor(manifest.driver_id)?.generation;
        Ok(ReleaseAuthorization {
            driver_id: manifest.driver_id,
            release_sequence: manifest.release_sequence,
            manifest_digest: manifest.manifest_sha256,
            generation,
        })
    }

    /// Check or advance the authenticated release floor before activation.
    /// Advancing the floor is irreversible. Provision and verify the image's
    /// own durable storage before calling this method for a new release.
    pub(crate) fn authorize_release(
        &self,
        store: &mut impl DriverReleaseStore,
    ) -> Result<(), DriverError> {
        let manifest = self.manifest();
        let driver_id = manifest.driver_id;
        let old = store.read_anchor(driver_id)?;
        if old != ReleaseAnchor::PROVISIONED_EMPTY {
            let bytes = store.read_slot(driver_id, old.slot())?;
            if old.generation == 0 || digest(&bytes) != old.digest {
                return Err(DriverError::RollbackUnverified);
            }
            let current = ReleaseRecord::decode(bytes);
            if current.driver_id != driver_id
                || current.generation != old.generation
                || current.sequence == 0
                || manifest.release_sequence < current.sequence
            {
                return Err(DriverError::RollbackUnverified);
            }
            if manifest.release_sequence == current.sequence {
                return if manifest.manifest_sha256 == current.manifest_digest {
                    Ok(())
                } else {
                    Err(DriverError::RollbackUnverified)
                };
            }
        }

        let generation = old
            .generation
            .checked_add(1)
            .ok_or(DriverError::RollbackUnverified)?;
        let next = ReleaseRecord {
            driver_id,
            sequence: manifest.release_sequence,
            generation,
            manifest_digest: manifest.manifest_sha256,
        }
        .encode();
        let new = ReleaseAnchor {
            generation,
            digest: digest(&next),
        };
        store.write_slot_durable(driver_id, new.slot(), &next)?;
        if store.read_slot(driver_id, new.slot())? != next {
            return Err(DriverError::RollbackUnverified);
        }
        store.commit_anchor(driver_id, old, new)?;
        if store.read_anchor(driver_id)? != new {
            return Err(DriverError::RollbackUnverified);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        CANONICAL_MANIFEST_BYTES, DriverManifest, DriverPackage, PciIdentity, TrustedDriver,
        TrustedSigningKey, sha256, verify_driver_package_with_registries,
    };
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const DRIVER_ID: u32 = 7;
    const DENIED: Result<(), DriverError> = Err(DriverError::RollbackUnverified);
    const HARDWARE: PciIdentity = PciIdentity {
        vendor_id: 0x1af4,
        device_id: 0x1050,
        subsystem_vendor_id: 0x1af4,
        subsystem_device_id: 0x1100,
        revision: 1,
        class: 3,
        subclass: 0,
        programming_interface: 0,
    };

    struct SignedPackage {
        driver: TrustedDriver,
        bytes: [u8; CANONICAL_MANIFEST_BYTES],
        signature: [u8; 64],
        key: TrustedSigningKey,
        image: &'static [u8],
    }

    impl SignedPackage {
        fn new(sequence: u64, image: &'static [u8]) -> Self {
            let signer = SigningKey::from_bytes(&[37; 32]);
            let mut manifest = DriverManifest {
                driver_id: DRIVER_ID,
                abi_version: 1,
                signing_key_id: 1,
                release_sequence: sequence,
                hardware: HARDWARE,
                image_sha256: sha256(image),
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
                    key_id: 1,
                    public_key: signer.verifying_key().to_bytes(),
                },
                image,
            }
        }

        fn authorize(&self, store: &mut Store) -> Result<(), DriverError> {
            verify_driver_package_with_registries(
                &[self.driver],
                &[self.key],
                HARDWARE,
                1,
                DriverPackage {
                    manifest: &self.driver.manifest,
                    manifest_bytes: &self.bytes,
                    image_bytes: self.image,
                    signature: &self.signature,
                },
            )?
            .authorize_release(store)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Failure {
        TornWrite,
        BeforeCommit,
        AfterCommit,
    }

    struct Store {
        anchor: Option<ReleaseAnchor>,
        slots: [Option<[u8; RECORD_BYTES]>; 2],
        failure: Option<Failure>,
        commits: u32,
    }

    impl Store {
        fn provisioned() -> Self {
            Self {
                anchor: Some(ReleaseAnchor::PROVISIONED_EMPTY),
                slots: [None; 2],
                failure: None,
                commits: 0,
            }
        }
    }

    impl DriverReleaseStore for Store {
        fn read_anchor(&mut self, driver_id: u32) -> Result<ReleaseAnchor, DriverError> {
            assert_eq!(driver_id, DRIVER_ID);
            self.anchor.ok_or(DriverError::RollbackUnverified)
        }

        fn read_slot(
            &mut self,
            driver_id: u32,
            slot: usize,
        ) -> Result<[u8; RECORD_BYTES], DriverError> {
            assert_eq!(driver_id, DRIVER_ID);
            self.slots[slot].ok_or(DriverError::RollbackUnverified)
        }

        fn write_slot_durable(
            &mut self,
            driver_id: u32,
            slot: usize,
            bytes: &[u8; RECORD_BYTES],
        ) -> Result<(), DriverError> {
            assert_eq!(driver_id, DRIVER_ID);
            let mut staged = *bytes;
            if self.failure == Some(Failure::TornWrite) {
                staged[RECORD_BYTES - 1] ^= 1;
            }
            self.slots[slot] = Some(staged);
            Ok(())
        }

        fn commit_anchor(
            &mut self,
            driver_id: u32,
            old: ReleaseAnchor,
            new: ReleaseAnchor,
        ) -> Result<(), DriverError> {
            assert_eq!(driver_id, DRIVER_ID);
            if self.anchor != Some(old) || self.failure == Some(Failure::BeforeCommit) {
                return DENIED;
            }
            assert_eq!(new.generation, old.generation + 1);
            assert_eq!(digest(&self.slots[new.slot()].unwrap()), new.digest);
            self.anchor = Some(new);
            self.commits += 1;
            if self.failure == Some(Failure::AfterCommit) {
                return DENIED;
            }
            Ok(())
        }
    }

    #[test]
    fn signed_release_sequences_advance_and_equal_sequences_require_the_same_manifest() {
        let first = SignedPackage::new(1, b"one");
        let second = SignedPackage::new(3, b"three");
        let conflict = SignedPackage::new(3, b"another package signed at sequence three");
        let mut store = Store::provisioned();
        assert_eq!(first.authorize(&mut store), Ok(()));
        assert_eq!(second.authorize(&mut store), Ok(()));
        assert_eq!(first.authorize(&mut store), DENIED);
        assert_eq!(conflict.authorize(&mut store), DENIED);
        assert_eq!(second.authorize(&mut store), Ok(()));
        assert_eq!(store.commits, 2);
    }

    #[test]
    fn power_loss_before_anchor_commit_keeps_the_last_committed_package() {
        let first = SignedPackage::new(1, b"first");
        let second = SignedPackage::new(2, b"second");
        for failure in [Failure::TornWrite, Failure::BeforeCommit] {
            let mut store = Store::provisioned();
            assert_eq!(first.authorize(&mut store), Ok(()));
            let original = store.anchor;
            store.failure = Some(failure);
            assert_eq!(second.authorize(&mut store), DENIED);
            assert_eq!(store.anchor, original);
            store.failure = None;
            assert_eq!(first.authorize(&mut store), Ok(()));
            assert_eq!(second.authorize(&mut store), Ok(()));
            assert_eq!(first.authorize(&mut store), DENIED);
        }
    }

    #[test]
    fn losing_the_commit_response_cannot_roll_back_a_committed_floor() {
        let first = SignedPackage::new(1, b"first");
        let second = SignedPackage::new(2, b"second");
        let mut store = Store::provisioned();
        assert_eq!(first.authorize(&mut store), Ok(()));
        store.failure = Some(Failure::AfterCommit);
        assert_eq!(second.authorize(&mut store), DENIED);
        store.failure = None;
        assert_eq!(first.authorize(&mut store), DENIED);
        assert_eq!(second.authorize(&mut store), Ok(()));
        assert_eq!(store.commits, 2);
    }

    #[test]
    fn missing_anchor_and_replayed_slots_fail_closed() {
        let first = SignedPackage::new(1, b"first");
        let second = SignedPackage::new(2, b"second");
        let third = SignedPackage::new(3, b"third");
        let mut store = Store::provisioned();
        store.anchor = None;
        assert_eq!(first.authorize(&mut store), DENIED);
        assert_eq!(store.commits, 0);

        store = Store::provisioned();
        assert_eq!(first.authorize(&mut store), Ok(()));
        let old_slots = store.slots;
        assert_eq!(second.authorize(&mut store), Ok(()));
        store.slots = old_slots;
        assert_eq!(first.authorize(&mut store), DENIED);
        assert_eq!(third.authorize(&mut store), DENIED);
        assert_eq!(store.commits, 2);
    }
}
