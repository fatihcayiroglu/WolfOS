//! Isolated QEMU signed update proof. Never provision this fixture's
//! public key in TRUSTED_IMAGE_KEYS: it is the RFC 8032 test key, whose
//! private seed is public. Only this feature may use it. No production
//! DMA, boot-image execution or health confirmation is claimed here.
use limine::memmap::Entry;
use crate::boot_image_check::{self as image_check, ImageKey, ImageRefusal, SignedImage, SystemImageManifest, TRUSTED_IMAGE_KEYS};
use crate::boot_slots::{Decision, Manifest, Record, Refusal, Slot, SlotRecord, SlotState};
use crate::boot_volume::{self, BlockDevice, BootAttempt, ConfirmError, Extent, ImageSource, IoError, UpdateError};
use crate::nvme_driver_smoke::{self, Frames, Writable};

const BLOCKS: u64 = 2304;
const A: Extent = Extent { first: 64, last: 1023 };
const B: Extent = Extent { first: 1024, last: 1983 };
const RECORD: Extent = Extent { first: 40, last: 41 };
const DATA: Extent = Extent { first: 1984, last: 2270 };
const UPDATE_LEN: u64 = 5003;

// Public RFC 8032 fixture. No private key in the kernel or host runner.
const KEY: ImageKey = ImageKey { key_id: 1, public_key: [0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a] };
const UPDATE: SignedImage = SignedImage {
    manifest: [0x57, 0x53, 0x49, 0x4d, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x8b, 0x13, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x39, 0xda, 0xe3, 0x4c, 0x20, 0x35, 0x91, 0xfb, 0x1e, 0xf5, 0x10, 0xfa, 0xbe, 0x4e, 0x75, 0x93, 0x3c, 0xa4, 0x5c, 0x89, 0xfa, 0x7c, 0x68, 0x18, 0x47, 0x1b, 0xfd, 0x53, 0x83, 0xc8, 0x6d, 0x08, 0x01, 0x00, 0x00, 0x00],
    signature: [0x0a, 0x0c, 0x8f, 0x40, 0xec, 0x45, 0x0b, 0x87, 0xa6, 0x0f, 0xc7, 0xe2, 0xae, 0xb7, 0x53, 0x37, 0x54, 0xbc, 0xae, 0xde, 0x36, 0xbf, 0xd2, 0x96, 0x8e, 0xe6, 0x51, 0xbb, 0xe7, 0xc2, 0xba, 0x7d, 0x9e, 0x60, 0x51, 0xe4, 0xc0, 0x23, 0x5a, 0x4b, 0x9d, 0x06, 0x0f, 0x28, 0x69, 0x62, 0x0e, 0x95, 0x6a, 0xa9, 0x29, 0x27, 0x0c, 0x39, 0x07, 0x79, 0xae, 0x85, 0xaa, 0xe8, 0x60, 0xfe, 0x9b, 0x05],
};

impl BlockDevice for Writable<'_> {
    fn block_size(&self) -> usize { self.block_bytes() }
    fn blocks(&self) -> u64 { Writable::blocks(self) }
    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<(), IoError> {
        Writable::read(self, lba, out).map_err(|_| IoError)
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), IoError> {
        Writable::write(self, lba, data).map_err(|_| IoError)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        Writable::flush(self).map_err(|_| IoError)
    }
}

struct Source { reads: u64 }

impl ImageSource for Source {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), IoError> {
        if offset.checked_add(out.len() as u64).is_none_or(|end| end > UPDATE_LEN) {
            return Err(IoError);
        }
        self.reads += 1;
        for (i, byte) in out.iter_mut().enumerate() {
            let at = offset + i as u64;
            *byte = (at * 17 + (at >> 8) + 8) as u8;
        }
        Ok(())
    }
}

fn check_disk(dev: &mut Writable<'_>, scratch: &mut [u8]) -> Result<&'static str, &'static str> {
    if dev.block_size() != 512 || dev.blocks() != BLOCKS || !TRUSTED_IMAGE_KEYS.is_empty() {
        return Err("not_isolated_fixture");
    }
    let layout = boot_volume::find_layout(dev, scratch).map_err(|_| "layout")?;
    if layout.record != RECORD || layout.slots != [A, B] || layout.data != Some(DATA) {
        return Err("fixture_layout");
    }
    let (record, _) = boot_volume::load_record(dev, scratch, &layout).map_err(|_| "record")?;
    // Require the independently signed version 7 image before any mutation.
    let a = boot_volume::read_slot(dev, scratch, A).map_err(|_| "slot_a")?;
    if record.slot(Slot::A).manifest.version != 7
        || record.slot(Slot::A).state != SlotState::Good
        || image_check::verify(&[KEY], &record.slot(Slot::A).manifest, Some(&a)).is_err()
    {
        return Err("fixture_active");
    }

    // The actual production trust path still refuses every system image
    // and must not mutate this test disk, even with valid fixture signatures.
    let production = boot_volume::prepare_boot(dev, scratch).map_err(|_| "production_boot")?;
    if !matches!(production.decision, Decision::Recovery { .. })
        || dev.writes != 0 || dev.flushes != 0
    {
        return Err("production_not_closed");
    }

    match (record.generation, record.active, record.slot(Slot::B).state, record.floor) {
        (0, Slot::A, SlotState::Empty, 7) => {
            let mut source = Source { reads: 0 };
            if !matches!(boot_volume::install_update(dev, scratch, &UPDATE, &mut source),
                Err(UpdateError::Untrusted(ImageRefusal::UnknownKey)))
                || source.reads != 0 || dev.writes != 0 || dev.flushes != 0
            {
                return Err("production_installer_not_closed");
            }
            let mut bad = UPDATE;
            bad.signature[0] ^= 1;
            if !matches!(boot_volume::install_update_with_keys(dev, scratch, &[KEY], &bad, &mut source),
                Err(UpdateError::Untrusted(ImageRefusal::BadSignature)))
                || source.reads != 0 || dev.writes != 0 || dev.flushes != 0
            {
                return Err("bad_signature_not_closed");
            }
            let installed = boot_volume::install_update_with_keys(dev, scratch, &[KEY], &UPDATE, &mut source)
                .map_err(|_| "install")?;
            if installed.slot != Slot::B || installed.record.generation != 2
                || installed.record.slot(Slot::B).state != (SlotState::Pending { tries: 3 })
                || dev.writes != 13 || dev.flushes != 3 || source.reads != 10
            {
                return Err("stage_evidence");
            }
            Ok("stage")
        }
        (2, Slot::B, SlotState::Pending { tries: 3 }, 7) => {
            let boot = boot_volume::prepare_boot_with_keys(dev, scratch, &[KEY]).map_err(|_| "prepare")?;
            if dev.writes != 1 || dev.flushes != 1 { return Err("prepare_durability"); }
            match boot.decision {
                Decision::Boot { slot: Slot::B, record: Some(next), fallback_from: None }
                    if next.generation == 3 && next.slot(Slot::B).state == (SlotState::Pending { tries: 2 }) => {
                    let mut loaded = [0u8; UPDATE_LEN as usize];
                    let (_, len) = boot_volume::copy_attempt_with_keys(dev, scratch, &[KEY], &boot, &mut loaded)
                        .map_err(|_| "handoff")?;
                    if len != loaded.len() || loaded.iter().enumerate().any(|(i, &byte)| {
                        let at = i as u64;
                        byte != (at * 17 + (at >> 8) + 8) as u8
                    }) || dev.writes != 1 || dev.flushes != 1 {
                        return Err("handoff_evidence");
                    }
                    crate::serial::write_fmt(format_args!("WOLFOS_UPDATE_HANDOFF_OK bytes={len} generation=3 executed=0\n"));
                    Ok("attempt")
                },
                Decision::Boot { slot: Slot::A, record: Some(next), fallback_from: Some((Slot::B, Refusal::ImageRejected)) }
                    if next.generation == 3 && next.slot(Slot::B).state == SlotState::Bad => Ok("fallback"),
                _ => Err("prepare_decision"),
            }
        }
        (3, Slot::B, SlotState::Pending { tries: 2 }, 7) => {
            // Only a simulation of the trusted handoff across fixture
            // boots. Reconstruct the expected generation and signed
            // manifests, not an identity copied from the current record.
            let old = SystemImageManifest::parse(&a.signed.manifest).map_err(|_| "old_manifest")?;
            let new = SystemImageManifest::parse(&UPDATE.manifest).map_err(|_| "new_manifest")?;
            let expected = Record {
                generation: 3, active: Slot::B, floor: 7,
                slots: [
                    SlotRecord { state: SlotState::Good, manifest: Manifest { version: 7, digest: old.image_sha256 } },
                    SlotRecord { state: SlotState::Pending { tries: 2 }, manifest: Manifest { version: 8, digest: new.image_sha256 } },
                ],
            };
            let receipt = BootAttempt::simulated_fixture(layout, expected);
            let mut previous = expected;
            previous.generation = 2;
            let stale = BootAttempt::simulated_fixture(layout, previous);
            if boot_volume::confirm_started_with_keys(dev, scratch, &[KEY], &stale) != Err(ConfirmError::StaleAttempt)
                || boot_volume::confirm_started(dev, scratch, &receipt) != Err(ConfirmError::Untrusted(ImageRefusal::UnknownKey))
                || dev.writes != 0 || dev.flushes != 0
            { return Err("confirmation_not_closed"); }
            let next = boot_volume::confirm_started_with_keys(dev, scratch, &[KEY], &receipt).map_err(|_| "confirm")?;
            if next.generation != 4 || next.floor != 8 || next.slot(Slot::B).state != SlotState::Good
                || dev.writes != 1 || dev.flushes != 1
            { return Err("confirm_evidence"); }
            Ok("confirm")
        }
        (4, Slot::B, SlotState::Good, 8) => {
            let boot = boot_volume::prepare_boot_with_keys(dev, scratch, &[KEY]).map_err(|_| "confirmed_boot")?;
            if !matches!(boot.decision, Decision::Boot { slot: Slot::B, record: None, fallback_from: None })
                || dev.writes != 0 || dev.flushes != 0
            { return Err("confirmed_evidence"); }
            Ok("confirmed")
        }
        _ => Err("unexpected_fixture_record"),
    }
}

fn prove(frames: &Frames, enabled: &mut bool) -> Result<(), &'static str> {
    let mut controller = nvme_driver_smoke::bring_up_polled(frames, enabled)?;
    let outcome = {
        let mut dev = Writable::new(&mut controller, frames);
        let result = check_disk(&mut dev, frames.scratch());
        if let Ok(phase) = result {
            crate::serial::write_fmt(format_args!(
                "WOLFOS_UPDATE_OK phase={phase} reads={} writes={} flushes={} production_keys=0 test_key=1\n",
                dev.reads, dev.writes, dev.flushes));
        }
        result
    };
    let shutdown = controller.shut_down();
    outcome?;
    shutdown?;
    Ok(())
}

pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    nvme_driver_smoke::session(hhdm, entries, prove).is_some()
}
