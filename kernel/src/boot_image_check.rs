//! Signature check for A/B system images: the `ImageCheck` that
//! `boot_slots::decide` asks before a slot may start.
//!
//! A system image ships with a signed manifest: its security version, its
//! length, its SHA-256 and the id of the key that signed it. The signature
//! is Ed25519 (strict verification) over a domain separator followed by
//! the manifest's canonical bytes, so a signature made for anything else,
//! a driver manifest included, never verifies here.
//!
//! A slot is accepted only if all of these hold:
//! - the caller measured the slot's image and supplied that measurement;
//! - the signed manifest parses, and its length and digest equal the
//!   measured image;
//! - the slot record names the same version and digest as the signed
//!   manifest, so the record cannot point an approved version at another
//!   image or the other way round;
//! - exactly one trusted key has the manifest's key id, that key is not
//!   the all-zero placeholder, and the signature verifies under it.
//!
//! `TRUSTED_IMAGE_KEYS` is empty until reviewed public keys are provisioned,
//! so the production check refuses every image and the boot decision falls
//! to Recovery. Host tests use keys derived from fixed seeds; none of them
//! is a production key.
//!
//! No allocation and no I/O: the caller reads the image and feeds it to
//! `Measure` in whatever chunks it reads.
#![cfg_attr(not(test), allow(dead_code))]

#[cfg(test)]
#[path = "boot_slots.rs"]
mod boot_slots;

use crate::boot_slots::{ImageCheck, Manifest, Slot};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

pub const DOMAIN: &[u8] = b"WolfOS system image v1\0";
const MAGIC: [u8; 4] = *b"WSIM";
const FORMAT: u8 = 1;
pub const MANIFEST_BYTES: usize = 4 + 1 + 8 + 8 + 32 + 4;
pub const SIGNED_MESSAGE_BYTES: usize = DOMAIN.len() + MANIFEST_BYTES;

/// Reviewed public keys allowed to sign system images. Empty until keys
/// are explicitly provisioned; never fill this with generated keys.
pub const TRUSTED_IMAGE_KEYS: [ImageKey; 0] = [];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageKey {
    pub key_id: u32,
    pub public_key: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemImageManifest {
    pub version: u64,
    pub image_len: u64,
    pub image_sha256: [u8; 32],
    pub key_id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Magic,
    Format,
}

impl SystemImageManifest {
    pub fn canonical_bytes(&self) -> [u8; MANIFEST_BYTES] {
        let mut out = [0u8; MANIFEST_BYTES];
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = FORMAT;
        out[5..13].copy_from_slice(&self.version.to_le_bytes());
        out[13..21].copy_from_slice(&self.image_len.to_le_bytes());
        out[21..53].copy_from_slice(&self.image_sha256);
        out[53..57].copy_from_slice(&self.key_id.to_le_bytes());
        out
    }

    pub fn parse(bytes: &[u8; MANIFEST_BYTES]) -> Result<Self, ManifestError> {
        if bytes[0..4] != MAGIC {
            return Err(ManifestError::Magic);
        }
        if bytes[4] != FORMAT {
            return Err(ManifestError::Format);
        }
        let u64_at = |at: usize| {
            let mut word = [0u8; 8];
            word.copy_from_slice(&bytes[at..at + 8]);
            u64::from_le_bytes(word)
        };
        let mut image_sha256 = [0u8; 32];
        image_sha256.copy_from_slice(&bytes[21..53]);
        let mut key_id = [0u8; 4];
        key_id.copy_from_slice(&bytes[53..57]);
        Ok(Self {
            version: u64_at(5),
            image_len: u64_at(13),
            image_sha256,
            key_id: u32::from_le_bytes(key_id),
        })
    }

    /// The exact bytes the signature covers.
    pub fn signed_message(&self) -> [u8; SIGNED_MESSAGE_BYTES] {
        let mut out = [0u8; SIGNED_MESSAGE_BYTES];
        out[..DOMAIN.len()].copy_from_slice(DOMAIN);
        out[DOMAIN.len()..].copy_from_slice(&self.canonical_bytes());
        out
    }
}

/// A manifest as it is stored next to the image: its canonical bytes and
/// the signature over `DOMAIN` followed by them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedImage {
    pub manifest: [u8; MANIFEST_BYTES],
    pub signature: [u8; 64],
}

/// SHA-256 and length of an image, fed in any chunks.
pub struct Measure {
    hasher: Sha256,
    len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measurement {
    pub sha256: [u8; 32],
    pub len: u64,
}

impl Measure {
    pub fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            len: 0,
        }
    }

    pub fn update(&mut self, chunk: &[u8]) {
        self.hasher.update(chunk);
        self.len = self.len.saturating_add(chunk.len() as u64);
    }

    pub fn finish(self) -> Measurement {
        Measurement {
            sha256: self.hasher.finalize().into(),
            len: self.len,
        }
    }
}

/// What the caller read from one slot: the stored signed manifest and the
/// measurement of the image bytes actually present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotEvidence {
    pub signed: SignedImage,
    pub measured: Measurement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRefusal {
    NotMeasured,
    Manifest(ManifestError),
    LengthMismatch,
    DigestMismatch,
    RecordMismatch,
    UnknownKey,
    AmbiguousKey,
    BadKey,
    BadSignature,
}

fn key_for(keys: &[ImageKey], key_id: u32) -> Result<&ImageKey, ImageRefusal> {
    let mut matches = keys.iter().filter(|key| key.key_id == key_id);
    let key = matches.next().ok_or(ImageRefusal::UnknownKey)?;
    if matches.next().is_some() {
        return Err(ImageRefusal::AmbiguousKey);
    }
    Ok(key)
}

/// Why `evidence` does not authorize starting the image the slot record
/// describes, or `Ok` with the verified manifest.
pub fn verify(
    keys: &[ImageKey],
    record: &Manifest,
    evidence: Option<&SlotEvidence>,
) -> Result<SystemImageManifest, ImageRefusal> {
    let evidence = evidence.ok_or(ImageRefusal::NotMeasured)?;
    let manifest =
        SystemImageManifest::parse(&evidence.signed.manifest).map_err(ImageRefusal::Manifest)?;
    if manifest.image_len != evidence.measured.len {
        return Err(ImageRefusal::LengthMismatch);
    }
    if manifest.image_sha256 != evidence.measured.sha256 {
        return Err(ImageRefusal::DigestMismatch);
    }
    if record.version != manifest.version || record.digest != manifest.image_sha256 {
        return Err(ImageRefusal::RecordMismatch);
    }
    let key = key_for(keys, manifest.key_id)?;
    if key.key_id == 0 || key.public_key.iter().all(|byte| *byte == 0) {
        return Err(ImageRefusal::BadKey);
    }
    let verifying_key =
        VerifyingKey::from_bytes(&key.public_key).map_err(|_| ImageRefusal::BadKey)?;
    verifying_key
        .verify_strict(
            &manifest.signed_message(),
            &Signature::from_bytes(&evidence.signed.signature),
        )
        .map_err(|_| ImageRefusal::BadSignature)?;
    Ok(manifest)
}

/// The `ImageCheck` handed to `boot_slots::decide`: per-slot evidence
/// checked against a key list.
pub struct SignatureCheck<'a> {
    keys: &'a [ImageKey],
    slots: [Option<SlotEvidence>; 2],
}

impl<'a> SignatureCheck<'a> {
    /// The production check: only provisioned keys.
    pub fn trusted(a: Option<SlotEvidence>, b: Option<SlotEvidence>) -> SignatureCheck<'static> {
        SignatureCheck {
            keys: &TRUSTED_IMAGE_KEYS,
            slots: [a, b],
        }
    }

    /// A check against an explicit key list. Boot code passes
    /// `TRUSTED_IMAGE_KEYS`; host tests pass fixed-seed test keys.
    pub(crate) fn with_keys(
        keys: &'a [ImageKey],
        a: Option<SlotEvidence>,
        b: Option<SlotEvidence>,
    ) -> Self {
        Self {
            keys,
            slots: [a, b],
        }
    }

    pub fn check(
        &self,
        slot: Slot,
        record: &Manifest,
    ) -> Result<SystemImageManifest, ImageRefusal> {
        let evidence = match slot {
            Slot::A => self.slots[0].as_ref(),
            Slot::B => self.slots[1].as_ref(),
        };
        verify(self.keys, record, evidence)
    }
}

impl ImageCheck for SignatureCheck<'_> {
    fn accepts(&self, slot: Slot, manifest: &Manifest) -> bool {
        self.check(slot, manifest).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot_slots::{self, Decision, Record, Refusal, SlotState};
    use ed25519_dalek::{Signer, SigningKey};

    // Test-only keys from fixed seeds. Never provisioned.
    fn signer(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn key(id: u32, seed: u8) -> ImageKey {
        ImageKey {
            key_id: id,
            public_key: signer(seed).verifying_key().to_bytes(),
        }
    }

    fn measure(image: &[u8]) -> Measurement {
        let mut measure = Measure::new();
        measure.update(image);
        measure.finish()
    }

    fn signed(image: &[u8], version: u64, key_id: u32, seed: u8) -> (SlotEvidence, Manifest) {
        let measured = measure(image);
        let manifest = SystemImageManifest {
            version,
            image_len: measured.len,
            image_sha256: measured.sha256,
            key_id,
        };
        let signature = signer(seed).sign(&manifest.signed_message()).to_bytes();
        (
            SlotEvidence {
                signed: SignedImage {
                    manifest: manifest.canonical_bytes(),
                    signature,
                },
                measured,
            },
            Manifest {
                version,
                digest: measured.sha256,
            },
        )
    }

    const IMAGE_A: &[u8] = b"WolfOS system image, version 7";
    const IMAGE_B: &[u8] = b"WolfOS system image, version 8";

    #[test]
    fn production_has_no_keys_and_refuses_every_image() {
        assert!(TRUSTED_IMAGE_KEYS.is_empty());
        let (evidence, record) = signed(IMAGE_A, 7, 1, 41);
        let check = SignatureCheck::trusted(Some(evidence), Some(evidence));
        assert_eq!(check.check(Slot::A, &record), Err(ImageRefusal::UnknownKey));
        let boot = Record::install(record);
        assert_eq!(
            boot_slots::decide(&boot, &check),
            Decision::Recovery {
                refusals: [Refusal::ImageRejected, Refusal::Empty],
            }
        );
    }

    #[test]
    fn a_signed_measured_image_matching_its_record_is_accepted() {
        let keys = [key(1, 41)];
        let (evidence, record) = signed(IMAGE_A, 7, 1, 41);
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        let manifest = check.check(Slot::A, &record).unwrap();
        assert_eq!(manifest.version, 7);
        assert_eq!(manifest.image_len, IMAGE_A.len() as u64);
        assert!(check.accepts(Slot::A, &record));
        assert_eq!(
            check.check(Slot::B, &record),
            Err(ImageRefusal::NotMeasured)
        );
    }

    #[test]
    fn measurement_does_not_depend_on_chunking() {
        let whole = measure(IMAGE_A);
        let mut chunked = Measure::new();
        for chunk in IMAGE_A.chunks(3) {
            chunked.update(chunk);
        }
        chunked.update(&[]);
        assert_eq!(chunked.finish(), whole);
        // SHA-256("abc"), FIPS 180-2 appendix B.1.
        assert_eq!(measure(b"abc").sha256[..4], [0xba, 0x78, 0x16, 0xbf]);
    }

    #[test]
    fn a_changed_image_is_refused_even_with_a_valid_signature() {
        let keys = [key(1, 41)];
        let (mut evidence, record) = signed(IMAGE_A, 7, 1, 41);
        evidence.measured = measure(IMAGE_B);
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::DigestMismatch)
        );
        let mut longer = IMAGE_A.to_vec();
        longer.push(0);
        evidence.measured = measure(&longer);
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::LengthMismatch)
        );
    }

    #[test]
    fn a_record_that_disagrees_with_the_signed_manifest_is_refused() {
        let keys = [key(1, 41)];
        let (evidence, record) = signed(IMAGE_A, 7, 1, 41);
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        let newer = Manifest {
            version: 8,
            ..record
        };
        assert_eq!(
            check.check(Slot::A, &newer),
            Err(ImageRefusal::RecordMismatch)
        );
        let other = Manifest {
            digest: measure(IMAGE_B).sha256,
            ..record
        };
        assert_eq!(
            check.check(Slot::A, &other),
            Err(ImageRefusal::RecordMismatch)
        );
    }

    #[test]
    fn tampering_with_any_signed_byte_is_refused() {
        let keys = [key(1, 41)];
        let (evidence, record) = signed(IMAGE_A, 7, 1, 41);
        for byte in 0..64 {
            let mut bad = evidence;
            bad.signed.signature[byte] ^= 1;
            let check = SignatureCheck::with_keys(&keys, Some(bad), None);
            assert!(!check.accepts(Slot::A, &record), "signature byte {byte}");
        }
        // A re-signed version bump with the old signature: record and
        // manifest agree, the signature does not.
        let mut bumped = evidence;
        let mut manifest = SystemImageManifest::parse(&evidence.signed.manifest).unwrap();
        manifest.version = 8;
        bumped.signed.manifest = manifest.canonical_bytes();
        let check = SignatureCheck::with_keys(&keys, Some(bumped), None);
        assert_eq!(
            check.check(
                Slot::A,
                &Manifest {
                    version: 8,
                    ..record
                }
            ),
            Err(ImageRefusal::BadSignature)
        );
    }

    #[test]
    fn wrong_unknown_duplicate_and_placeholder_keys_are_refused() {
        let (evidence, record) = signed(IMAGE_A, 7, 1, 41);
        // Signed by another key that claims id 1.
        let (forged, _) = signed(IMAGE_A, 7, 1, 42);
        let keys = [key(1, 41)];
        let check = SignatureCheck::with_keys(&keys, Some(forged), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::BadSignature)
        );
        let keys = [key(2, 41)];
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        assert_eq!(check.check(Slot::A, &record), Err(ImageRefusal::UnknownKey));
        let keys = [key(1, 41), key(1, 41)];
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::AmbiguousKey)
        );
        let keys = [ImageKey {
            key_id: 1,
            public_key: [0; 32],
        }];
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        assert_eq!(check.check(Slot::A, &record), Err(ImageRefusal::BadKey));
        let (zero_id, zero_record) = signed(IMAGE_A, 7, 0, 41);
        let keys = [key(0, 41)];
        let check = SignatureCheck::with_keys(&keys, Some(zero_id), None);
        assert_eq!(
            check.check(Slot::A, &zero_record),
            Err(ImageRefusal::BadKey)
        );
    }

    #[test]
    fn a_signature_without_the_domain_separator_is_refused() {
        let keys = [key(1, 41)];
        let (mut evidence, record) = signed(IMAGE_A, 7, 1, 41);
        let bare = signer(41).sign(&evidence.signed.manifest).to_bytes();
        evidence.signed.signature = bare;
        let check = SignatureCheck::with_keys(&keys, Some(evidence), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::BadSignature)
        );
    }

    #[test]
    fn manifests_round_trip_and_bad_headers_are_refused() {
        let (evidence, _) = signed(IMAGE_A, 7, 9, 41);
        let manifest = SystemImageManifest::parse(&evidence.signed.manifest).unwrap();
        assert_eq!(manifest.canonical_bytes(), evidence.signed.manifest);
        assert_eq!(manifest.key_id, 9);
        let keys = [key(9, 41)];
        let record = Manifest {
            version: 7,
            digest: manifest.image_sha256,
        };
        let mut bad = evidence;
        bad.signed.manifest[0] = b'X';
        let check = SignatureCheck::with_keys(&keys, Some(bad), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::Manifest(ManifestError::Magic))
        );
        let mut bad = evidence;
        bad.signed.manifest[4] = 2;
        let check = SignatureCheck::with_keys(&keys, Some(bad), None);
        assert_eq!(
            check.check(Slot::A, &record),
            Err(ImageRefusal::Manifest(ManifestError::Format))
        );
        assert_eq!(&manifest.signed_message()[..DOMAIN.len()], DOMAIN);
    }

    #[test]
    fn an_update_with_a_tampered_image_falls_back_to_the_confirmed_slot() {
        let keys = [key(1, 41)];
        let (old, old_record) = signed(IMAGE_A, 7, 1, 41);
        let (mut new, new_record) = signed(IMAGE_B, 8, 1, 41);
        let installed = Record::install(old_record);
        let cleared = boot_slots::clear_inactive(&installed).unwrap();
        let staged = boot_slots::stage(&cleared, new_record).unwrap();
        assert_eq!(staged.active, Slot::B);

        // Untouched: the update starts.
        let check = SignatureCheck::with_keys(&keys, Some(old), Some(new));
        match boot_slots::decide(&staged, &check) {
            Decision::Boot {
                slot: Slot::B,
                fallback_from: None,
                ..
            } => {}
            other => panic!("{other:?}"),
        }

        // The image in B was changed after staging: A starts, B is Bad.
        new.measured = measure(b"WolfOS system image, version 8!");
        let check = SignatureCheck::with_keys(&keys, Some(old), Some(new));
        match boot_slots::decide(&staged, &check) {
            Decision::Boot {
                slot: Slot::A,
                record: Some(next),
                fallback_from: Some((Slot::B, Refusal::ImageRejected)),
            } => {
                assert_eq!(next.active, Slot::A);
                assert_eq!(next.slot(Slot::B).state, SlotState::Bad);
            }
            other => panic!("{other:?}"),
        }
    }
}
