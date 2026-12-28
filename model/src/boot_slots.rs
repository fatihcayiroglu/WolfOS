//! A/B boot slots for WolfUpdate and WolfOS Recovery: which system image
//! to start, with anti-rollback, a bounded number of tries for an update
//! that has not yet proven itself, and a record that survives power loss
//! at any byte.
//!
//! Policy:
//! - Before an update's image is written, `clear_inactive` records the slot
//!   that is not active as Empty, so no record names a half-written image.
//! - An update is then staged into that slot, as Pending with
//!   `DEFAULT_TRIES` tries, and becomes the active slot. Staging is refused
//!   while the active slot is itself unconfirmed (that would overwrite the
//!   only known-good fallback) and for any version below the floor.
//! - Each boot of a Pending slot uses one try. The decrement is written
//!   before the slot is started, so a crash during that boot cannot hand
//!   it the same try again.
//! - A slot boots only if it holds an image, has tries left or is Good,
//!   is at or above the anti-rollback floor, and the image check accepts
//!   its manifest. Otherwise the other slot is tried; a refused active slot
//!   is marked Bad and the fallback becomes active. With neither bootable,
//!   the decision is Recovery, naming why each slot was refused.
//! - Only `confirm`, called once the booted system has proven itself,
//!   makes a Pending slot Good and raises the floor to its version. An
//!   older Good slot below the new floor is then refused: a confirmed
//!   update cannot be rolled back, while an unconfirmed one still can.
//!
//! The image check is supplied by the caller (`ImageCheck`): production
//! verifies a signature over the manifest and the image digest against
//! provisioned keys. This module holds no keys and does no cryptography.
//!
//! Persistence: the record is kept as two fixed 128-byte copies with a
//! generation number and a CRC-32. A new record always goes to the copy
//! that does not hold the newest valid record, so a write torn at any byte
//! leaves the previous record intact in the other copy, and loading picks
//! the valid copy with the higher generation. A CRC detects corruption; it
//! is not authentication.
//!
//! No allocation, no I/O; the caller reads and writes the copies.

pub const RECORD_BYTES: usize = 128;
pub const DEFAULT_TRIES: u8 = 3;
const MAGIC: [u8; 4] = *b"WBSR";
const FORMAT: u8 = 1;
const SLOT_OFFSET: usize = 20;
const SLOT_BYTES: usize = 42;
const RESERVED_START: usize = SLOT_OFFSET + 2 * SLOT_BYTES;
const CRC_OFFSET: usize = RECORD_BYTES - 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub const fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Slot::A => 0,
            Slot::B => 1,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Slot::A => "a",
            Slot::B => "b",
        }
    }

    /// The slot a kernel's command line says it was started from, and
    /// whether on trial. A kernel started from anything but an installed
    /// disk has no such line.
    pub fn from_command_line(line: &str) -> Option<(Self, bool)> {
        match line {
            "slot=a" => Some((Self::A, false)),
            "slot=b" => Some((Self::B, false)),
            "slot=a trial" => Some((Self::A, true)),
            "slot=b trial" => Some((Self::B, true)),
            _ => None,
        }
    }
}

/// What a slot holds: the image's security version and digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: u64,
    pub digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    Empty,
    /// Staged and not yet confirmed; this many boots left.
    Pending {
        tries: u8,
    },
    /// Confirmed by the system it started.
    Good,
    /// Refused or out of tries; never booted again until restaged.
    Bad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotRecord {
    pub state: SlotState,
    pub manifest: Manifest,
}

const EMPTY_SLOT: SlotRecord = SlotRecord {
    state: SlotState::Empty,
    manifest: Manifest {
        version: 0,
        digest: [0; 32],
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub generation: u32,
    pub active: Slot,
    /// Anti-rollback floor: the lowest version that may boot.
    pub floor: u64,
    pub slots: [SlotRecord; 2],
}

impl Record {
    /// A first install: `manifest` in slot A, already Good, floor at its
    /// version.
    pub fn install(manifest: Manifest) -> Record {
        Self::installed(Slot::A, manifest)
    }

    /// The same for a system that is in `slot` already.
    pub fn installed(slot: Slot, manifest: Manifest) -> Record {
        let mut record = Record {
            generation: 0,
            active: slot,
            floor: manifest.version,
            slots: [EMPTY_SLOT; 2],
        };
        *record.slot_mut(slot) = SlotRecord { state: SlotState::Good, manifest };
        record
    }

    pub fn slot(&self, slot: Slot) -> &SlotRecord {
        &self.slots[slot.index()]
    }

    fn slot_mut(&mut self, slot: Slot) -> &mut SlotRecord {
        &mut self.slots[slot.index()]
    }
}

/// Supplied by the caller: whether the image in `slot` is authentic and
/// matches `manifest`.
pub trait ImageCheck {
    fn accepts(&self, slot: Slot, manifest: &Manifest) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    Bad,
    OutOfTries,
    BelowFloor,
    ImageRejected,
    /// The record's generation cannot advance, so no state may change.
    RecordExhausted,
    /// The record could not be written, so a trial could not be counted.
    NotSaved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Persist `record`, if any, first, then start `slot`. A confirmed
    /// slot started as usual changes nothing, so nothing is written and the
    /// copies are not worn on every boot. `fallback_from` names the active
    /// slot that was refused, if the other one is being started.
    Boot {
        slot: Slot,
        record: Option<Record>,
        fallback_from: Option<(Slot, Refusal)>,
    },
    /// Neither slot may start; why, for A and B.
    Recovery { refusals: [Refusal; 2] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyError {
    /// The version is below the anti-rollback floor.
    Rollback,
    /// The active slot is unconfirmed: it may still need the other slot as
    /// its fallback.
    ActiveUnconfirmed,
    /// Only the active, Pending slot can be confirmed.
    NotPendingActive,
    GenerationExhausted,
    /// The other slot holds nothing that may start.
    NoPrevious,
}

fn refusal(record: &Record, slot: Slot, check: &impl ImageCheck) -> Option<Refusal> {
    let entry = record.slot(slot);
    match entry.state {
        SlotState::Empty => return Some(Refusal::Empty),
        SlotState::Bad => return Some(Refusal::Bad),
        SlotState::Pending { tries: 0 } => return Some(Refusal::OutOfTries),
        SlotState::Pending { .. } | SlotState::Good => {}
    }
    if entry.manifest.version < record.floor {
        return Some(Refusal::BelowFloor);
    }
    if !check.accepts(slot, &entry.manifest) {
        return Some(Refusal::ImageRejected);
    }
    None
}

fn next_generation(record: &Record) -> Result<Record, PolicyError> {
    let generation = record
        .generation
        .checked_add(1)
        .ok_or(PolicyError::GenerationExhausted)?;
    Ok(Record {
        generation,
        ..*record
    })
}

/// Decide what to start. A returned record must be written (see
/// `write_target`) before the slot is started.
pub fn decide(record: &Record, check: &impl ImageCheck) -> Decision {
    let active = record.active;
    let first = refusal(record, active, check);
    let second = refusal(record, active.other(), check);
    let (slot, fallback_from) = match (first, second) {
        (None, _) => (active, None),
        (Some(why), None) => (active.other(), Some((active, why))),
        (Some(a_or_active), Some(other)) => {
            let mut refusals = [a_or_active, other];
            if active == Slot::B {
                refusals.swap(0, 1);
            }
            return Decision::Recovery { refusals };
        }
    };
    let pending = matches!(record.slot(slot).state, SlotState::Pending { .. });
    if fallback_from.is_none() && !pending {
        return Decision::Boot {
            slot,
            record: None,
            fallback_from,
        };
    }
    let Ok(mut next) = next_generation(record) else {
        // No further record can be written; nothing may change state.
        return Decision::Recovery {
            refusals: [Refusal::RecordExhausted; 2],
        };
    };
    if let Some((refused, why)) = fallback_from {
        // An empty slot stays empty; anything else refused is Bad.
        if why != Refusal::Empty {
            next.slot_mut(refused).state = SlotState::Bad;
        }
        next.active = slot;
    }
    if let SlotState::Pending { tries } = next.slot(slot).state {
        next.slot_mut(slot).state = SlotState::Pending { tries: tries - 1 };
    }
    Decision::Boot {
        slot,
        record: Some(next),
        fallback_from,
    }
}

/// Before the inactive slot's image is overwritten: record it as Empty,
/// so no record ever names an image that is half written. Write this
/// record, then the image, then the one from `stage`.
pub fn clear_inactive(record: &Record) -> Result<Record, PolicyError> {
    if record.slot(record.active).state != SlotState::Good {
        return Err(PolicyError::ActiveUnconfirmed);
    }
    let mut next = next_generation(record)?;
    *next.slot_mut(record.active.other()) = EMPTY_SLOT;
    Ok(next)
}

/// Stage `manifest` into the inactive slot as the next system to start.
pub fn stage(record: &Record, manifest: Manifest) -> Result<Record, PolicyError> {
    if manifest.version < record.floor {
        return Err(PolicyError::Rollback);
    }
    if record.slot(record.active).state != SlotState::Good {
        return Err(PolicyError::ActiveUnconfirmed);
    }
    let mut next = next_generation(record)?;
    let target = record.active.other();
    *next.slot_mut(target) = SlotRecord {
        state: SlotState::Pending {
            tries: DEFAULT_TRIES,
        },
        manifest,
    };
    next.active = target;
    Ok(next)
}

/// The running system, started from `slot`, has proven itself.
pub fn confirm(record: &Record, slot: Slot) -> Result<Record, PolicyError> {
    if slot != record.active || !matches!(record.slot(slot).state, SlotState::Pending { .. }) {
        return Err(PolicyError::NotPendingActive);
    }
    let mut next = next_generation(record)?;
    next.slot_mut(slot).state = SlotState::Good;
    next.floor = next.floor.max(record.slot(slot).manifest.version);
    Ok(next)
}

/// Start the other slot from now on. The one active until now keeps its
/// state, so this can be undone the same way.
pub fn switch_back(record: &Record) -> Result<Record, PolicyError> {
    let other = record.slot(record.active.other());
    if !matches!(other.state, SlotState::Good | SlotState::Pending { tries: 1.. }) {
        return Err(PolicyError::NoPrevious);
    }
    if other.manifest.version < record.floor {
        return Err(PolicyError::Rollback);
    }
    let mut next = next_generation(record)?;
    next.active = record.active.other();
    Ok(next)
}

/// What `choose` starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub slot: Slot,
    /// It has not proven itself yet: one of its tries was used for this.
    pub trial: bool,
    /// Why the active slot was not started, if it was not.
    pub refused: Option<Refusal>,
}

/// Pick the slot to start now (WolfStart, ADR-0459). `previous` asks for the
/// slot that is not active, once. `save` makes a record durable and says
/// whether it did: a slot on trial starts only after its try was counted, so
/// without a disk to write to only a confirmed one starts.
pub fn choose(
    record: &Record,
    check: &impl ImageCheck,
    previous: bool,
    mut save: impl FnMut(&Record) -> bool,
) -> Result<Choice, [Refusal; 2]> {
    let good = |slot: Slot| record.slot(slot).state == SlotState::Good && refusal(record, slot, check).is_none();
    if previous && good(record.active.other()) {
        return Ok(Choice { slot: record.active.other(), trial: false, refused: None });
    }
    match decide(record, check) {
        Decision::Boot { slot, record: None, .. } => Ok(Choice { slot, trial: false, refused: None }),
        Decision::Boot { slot, record: Some(next), fallback_from } => {
            let refused = fallback_from.map(|(_, why)| why);
            if save(&next) {
                let trial = matches!(next.slot(slot).state, SlotState::Pending { .. });
                return Ok(Choice { slot, trial, refused });
            }
            [slot, slot.other()]
                .into_iter()
                .find(|slot| good(*slot))
                .map(|slot| Choice { slot, trial: false, refused: refused.or(Some(Refusal::NotSaved)) })
                .ok_or([Refusal::NotSaved; 2])
        }
        Decision::Recovery { refusals } => {
            // With the generation used up nothing is written any more, and a
            // confirmed slot still starts.
            [record.active, record.active.other()]
                .into_iter()
                .find(|slot| good(*slot))
                .map(|slot| Choice { slot, trial: false, refused: Some(Refusal::RecordExhausted) })
                .ok_or(refusals)
        }
    }
}

// ---- Persistence ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    Magic,
    Format,
    Checksum,
    Reserved,
    Field,
}

/// CRC-32 (IEEE 802.3, reflected, as in zlib), bitwise.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

pub fn encode(record: &Record) -> [u8; RECORD_BYTES] {
    let mut out = [0u8; RECORD_BYTES];
    out[0..4].copy_from_slice(&MAGIC);
    out[4] = FORMAT;
    out[5] = record.active.index() as u8;
    out[8..12].copy_from_slice(&record.generation.to_le_bytes());
    out[12..20].copy_from_slice(&record.floor.to_le_bytes());
    for (index, slot) in record.slots.iter().enumerate() {
        let at = SLOT_OFFSET + index * SLOT_BYTES;
        let (state, tries) = match slot.state {
            SlotState::Empty => (0, 0),
            SlotState::Pending { tries } => (1, tries),
            SlotState::Good => (2, 0),
            SlotState::Bad => (3, 0),
        };
        out[at] = state;
        out[at + 1] = tries;
        out[at + 2..at + 10].copy_from_slice(&slot.manifest.version.to_le_bytes());
        out[at + 10..at + 42].copy_from_slice(&slot.manifest.digest);
    }
    let crc = crc32(&out[..CRC_OFFSET]);
    out[CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
    out
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

pub fn decode(bytes: &[u8; RECORD_BYTES]) -> Result<Record, CopyError> {
    if bytes[0..4] != MAGIC {
        return Err(CopyError::Magic);
    }
    if bytes[4] != FORMAT {
        return Err(CopyError::Format);
    }
    let mut crc = [0u8; 4];
    crc.copy_from_slice(&bytes[CRC_OFFSET..]);
    if u32::from_le_bytes(crc) != crc32(&bytes[..CRC_OFFSET]) {
        return Err(CopyError::Checksum);
    }
    if bytes[6..8] != [0, 0] || bytes[RESERVED_START..CRC_OFFSET].iter().any(|&b| b != 0) {
        return Err(CopyError::Reserved);
    }
    let active = match bytes[5] {
        0 => Slot::A,
        1 => Slot::B,
        _ => return Err(CopyError::Field),
    };
    let mut generation = [0u8; 4];
    generation.copy_from_slice(&bytes[8..12]);
    let mut slots = [EMPTY_SLOT; 2];
    for (index, slot) in slots.iter_mut().enumerate() {
        let at = SLOT_OFFSET + index * SLOT_BYTES;
        let tries = bytes[at + 1];
        let state = match (bytes[at], tries) {
            (0, 0) => SlotState::Empty,
            (1, tries) if tries <= DEFAULT_TRIES => SlotState::Pending { tries },
            (2, 0) => SlotState::Good,
            (3, 0) => SlotState::Bad,
            _ => return Err(CopyError::Field),
        };
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&bytes[at + 10..at + 42]);
        let manifest = Manifest {
            version: u64_at(bytes, at + 2),
            digest,
        };
        if state == SlotState::Empty && manifest != EMPTY_SLOT.manifest {
            return Err(CopyError::Field);
        }
        *slot = SlotRecord { state, manifest };
    }
    Ok(Record {
        generation: u32::from_le_bytes(generation),
        active,
        floor: u64_at(bytes, 12),
        slots,
    })
}

/// The newest valid record of the two copies, and which copy holds it;
/// `None` when neither copy is valid or equal-generation records disagree
/// (start Recovery). A CRC validates bytes, not the authority of one
/// conflicting history over another.
pub fn load(copies: [&[u8; RECORD_BYTES]; 2]) -> Option<(Record, usize)> {
    match (decode(copies[0]), decode(copies[1])) {
        (Ok(a), Ok(b)) if a.generation == b.generation && a != b => None,
        (Ok(a), Ok(b)) => Some(if b.generation > a.generation {
            (b, 1)
        } else {
            (a, 0)
        }),
        (Ok(a), Err(_)) => Some((a, 0)),
        (Err(_), Ok(b)) => Some((b, 1)),
        (Err(_), Err(_)) => None,
    }
}

/// Which copy a record that follows the one loaded from `loaded_from`
/// goes to: always the other one, so a torn write cannot reach the newest
/// valid record.
pub const fn write_target(loaded_from: usize) -> usize {
    1 - (loaded_from & 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: u64) -> Manifest {
        Manifest {
            version,
            digest: [version as u8; 32],
        }
    }

    /// Accepts every image except those listed.
    struct Check(&'static [(Slot, u64)]);

    impl ImageCheck for Check {
        fn accepts(&self, slot: Slot, manifest: &Manifest) -> bool {
            manifest.digest == [manifest.version as u8; 32]
                && !self.0.contains(&(slot, manifest.version))
        }
    }

    const ALL: Check = Check(&[]);

    /// The slot started and the record in force afterwards.
    fn boot(record: &Record, check: &impl ImageCheck) -> (Slot, Record) {
        match decide(record, check) {
            Decision::Boot {
                slot, record: next, ..
            } => (slot, next.unwrap_or(*record)),
            other => panic!("expected a boot, got {other:?}"),
        }
    }

    #[test]
    fn a_confirmed_slot_boots_without_writing_the_record() {
        let record = Record::install(manifest(1));
        assert_eq!(
            decide(&record, &ALL),
            Decision::Boot {
                slot: Slot::A,
                record: None,
                fallback_from: None
            }
        );
    }

    #[test]
    fn a_confirmed_update_raises_the_floor_and_blocks_rollback() {
        let installed = Record::install(manifest(1));
        let staged = stage(&installed, manifest(2)).unwrap();
        assert_eq!(staged.active, Slot::B);
        assert_eq!(
            staged.slot(Slot::B).state,
            SlotState::Pending {
                tries: DEFAULT_TRIES
            }
        );
        let (slot, booted) = boot(&staged, &ALL);
        assert_eq!(slot, Slot::B);
        assert_eq!(booted.slot(Slot::B).state, SlotState::Pending { tries: 2 });
        // Before confirmation the old version may still start.
        assert_eq!(booted.floor, 1);
        let confirmed = confirm(&booted, Slot::B).unwrap();
        assert_eq!(confirmed.slot(Slot::B).state, SlotState::Good);
        assert_eq!(confirmed.floor, 2);
        // The old slot is now below the floor; an update to it is refused.
        assert_eq!(stage(&confirmed, manifest(1)), Err(PolicyError::Rollback));
        // If B's image is later rejected, A may not be used instead.
        assert_eq!(
            decide(&confirmed, &Check(&[(Slot::B, 2)])),
            Decision::Recovery {
                refusals: [Refusal::BelowFloor, Refusal::ImageRejected]
            }
        );
    }

    #[test]
    fn an_update_that_never_confirms_falls_back_after_its_tries() {
        let mut record = stage(&Record::install(manifest(1)), manifest(2)).unwrap();
        for left in (0..DEFAULT_TRIES).rev() {
            let (slot, next) = boot(&record, &ALL);
            assert_eq!(slot, Slot::B);
            assert_eq!(next.slot(Slot::B).state, SlotState::Pending { tries: left });
            record = next;
        }
        match decide(&record, &ALL) {
            Decision::Boot {
                slot,
                record: Some(next),
                fallback_from,
            } => {
                assert_eq!(slot, Slot::A);
                assert_eq!(fallback_from, Some((Slot::B, Refusal::OutOfTries)));
                assert_eq!(next.active, Slot::A);
                assert_eq!(next.slot(Slot::B).state, SlotState::Bad);
                assert_eq!(next.floor, 1);
                record = next;
            }
            other => panic!("{other:?}"),
        }
        // Bad stays refused, and a new update can be staged over it.
        assert_eq!(boot(&record, &ALL).0, Slot::A);
        let restaged = stage(&record, manifest(3)).unwrap();
        assert_eq!(restaged.active, Slot::B);
    }

    #[test]
    fn a_rejected_image_falls_back_and_is_marked_bad() {
        let staged = stage(&Record::install(manifest(1)), manifest(2)).unwrap();
        match decide(&staged, &Check(&[(Slot::B, 2)])) {
            Decision::Boot {
                slot,
                record: Some(record),
                fallback_from,
            } => {
                assert_eq!(slot, Slot::A);
                assert_eq!(fallback_from, Some((Slot::B, Refusal::ImageRejected)));
                assert_eq!(record.slot(Slot::B).state, SlotState::Bad);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn staging_never_overwrites_the_only_fallback() {
        let staged = stage(&Record::install(manifest(1)), manifest(2)).unwrap();
        // B is active and unconfirmed; staging would overwrite A.
        assert_eq!(
            stage(&staged, manifest(3)),
            Err(PolicyError::ActiveUnconfirmed)
        );
        assert_eq!(
            stage(&Record::install(manifest(5)), manifest(4)),
            Err(PolicyError::Rollback)
        );
        // Reinstalling the same version is allowed.
        assert!(stage(&Record::install(manifest(5)), manifest(5)).is_ok());
    }

    #[test]
    fn the_slot_being_overwritten_is_recorded_empty_first() {
        let confirmed = confirm(
            &boot(
                &stage(&Record::install(manifest(1)), manifest(2)).unwrap(),
                &ALL,
            )
            .1,
            Slot::B,
        )
        .unwrap();
        assert_eq!(confirmed.slot(Slot::A).state, SlotState::Good);
        let cleared = clear_inactive(&confirmed).unwrap();
        assert_eq!(*cleared.slot(Slot::A), EMPTY_SLOT);
        assert_eq!(cleared.active, Slot::B);
        assert_eq!(decode(&encode(&cleared)), Ok(cleared));
        // Power lost while the image is written: B still starts, A is
        // simply empty.
        assert_eq!(
            decide(&cleared, &ALL),
            Decision::Boot {
                slot: Slot::B,
                record: None,
                fallback_from: None
            }
        );
        let staged = stage(&cleared, manifest(3)).unwrap();
        assert_eq!(staged.active, Slot::A);
        // Never while the active slot is unconfirmed.
        assert_eq!(clear_inactive(&staged), Err(PolicyError::ActiveUnconfirmed));
    }

    #[test]
    fn only_the_active_pending_slot_can_be_confirmed() {
        let installed = Record::install(manifest(1));
        assert_eq!(
            confirm(&installed, Slot::A),
            Err(PolicyError::NotPendingActive)
        );
        let staged = stage(&installed, manifest(2)).unwrap();
        assert_eq!(
            confirm(&staged, Slot::A),
            Err(PolicyError::NotPendingActive)
        );
        assert!(confirm(&staged, Slot::B).is_ok());
    }

    #[test]
    fn nothing_bootable_means_recovery_with_both_reasons() {
        let mut record = Record::install(manifest(1));
        assert_eq!(
            decide(&record, &Check(&[(Slot::A, 1)])),
            Decision::Recovery {
                refusals: [Refusal::ImageRejected, Refusal::Empty]
            }
        );
        record.active = Slot::B;
        record.slots[1] = SlotRecord {
            state: SlotState::Bad,
            manifest: manifest(2),
        };
        record.slots[0].state = SlotState::Pending { tries: 0 };
        assert_eq!(
            decide(&record, &ALL),
            Decision::Recovery {
                refusals: [Refusal::OutOfTries, Refusal::Bad]
            }
        );
    }

    #[test]
    fn an_exhausted_generation_changes_nothing() {
        let mut record = Record::install(manifest(1));
        record.generation = u32::MAX;
        // A confirmed slot needs no write and still starts.
        assert!(matches!(
            decide(&record, &ALL),
            Decision::Boot { record: None, .. }
        ));
        assert_eq!(
            stage(&record, manifest(2)),
            Err(PolicyError::GenerationExhausted)
        );
        // A try that cannot be recorded is never spent.
        let mut staged = stage(&Record::install(manifest(1)), manifest(2)).unwrap();
        staged.generation = u32::MAX;
        assert_eq!(
            decide(&staged, &ALL),
            Decision::Recovery {
                refusals: [Refusal::RecordExhausted; 2]
            }
        );
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn records_round_trip_and_reject_damage() {
        let staged = stage(&Record::install(manifest(7)), manifest(9)).unwrap();
        let bytes = encode(&staged);
        assert_eq!(decode(&bytes), Ok(staged));
        for index in 0..RECORD_BYTES {
            for bit in 0..8 {
                let mut damaged = bytes;
                damaged[index] ^= 1 << bit;
                assert!(decode(&damaged).is_err(), "byte {index} bit {bit}");
            }
        }
        let mut bad_tries = staged;
        bad_tries.slots[1].state = SlotState::Pending {
            tries: DEFAULT_TRIES + 1,
        };
        assert_eq!(decode(&encode(&bad_tries)), Err(CopyError::Field));
        let mut ghost = staged;
        ghost.slots[0] = SlotRecord {
            state: SlotState::Empty,
            manifest: manifest(3),
        };
        assert_eq!(decode(&encode(&ghost)), Err(CopyError::Field));
    }

    #[test]
    fn load_prefers_the_newer_valid_copy() {
        let old = Record::install(manifest(1));
        let new = stage(&old, manifest(2)).unwrap();
        let (a, b) = (encode(&old), encode(&new));
        assert_eq!(load([&a, &b]), Some((new, 1)));
        assert_eq!(load([&b, &a]), Some((new, 0)));
        let blank = [0u8; RECORD_BYTES];
        assert_eq!(load([&blank, &a]), Some((old, 1)));
        assert_eq!(load([&blank, &blank]), None);
        assert_eq!(write_target(0), 1);
        assert_eq!(write_target(1), 0);
    }

    #[test]
    fn equal_generation_records_must_agree() {
        let old = Record::install(manifest(1));
        let mut conflict = old;
        conflict.floor += 1;
        let (a, b) = (encode(&old), encode(&conflict));
        assert!(decode(&a).is_ok() && decode(&b).is_ok());
        assert_eq!(load([&a, &a]), Some((old, 0)));
        assert_eq!(load([&a, &b]), None);
        assert_eq!(load([&b, &a]), None);
    }

    /// Every way a write of the next record can be cut short leaves either
    /// the previous record or the new one, never anything else.
    #[test]
    fn a_write_torn_at_any_byte_never_loses_or_invents_a_record() {
        let mut copies = [[0u8; RECORD_BYTES]; 2];
        let mut record = Record::install(manifest(1));
        copies[0] = encode(&record);
        // A sequence of updates, each written to the other copy.
        let steps: [fn(&Record) -> Record; 5] = [
            |r| stage(r, manifest(2)).unwrap(),
            |r| boot(r, &ALL).1,
            |r| confirm(r, Slot::B).unwrap(),
            |r| stage(r, manifest(3)).unwrap(),
            |r| boot(r, &Check(&[(Slot::A, 3)])).1,
        ];
        for step in steps {
            let (current, from) = load([&copies[0], &copies[1]]).unwrap();
            assert_eq!(current, record);
            let next = step(&current);
            let target = write_target(from);
            let new_bytes = encode(&next);
            // Torn: the first `cut` bytes are new, the rest are whatever the
            // target copy held before (or zeroes, or ones).
            for cut in 0..RECORD_BYTES {
                for filler in [None, Some(0u8), Some(0xff)] {
                    let mut torn = copies;
                    let tail = match filler {
                        None => copies[target],
                        Some(byte) => [byte; RECORD_BYTES],
                    };
                    torn[target][..cut].copy_from_slice(&new_bytes[..cut]);
                    torn[target][cut..].copy_from_slice(&tail[cut..]);
                    let (loaded, _) = load([&torn[0], &torn[1]]).expect("a record survives");
                    assert!(
                        loaded == current || loaded == next,
                        "cut {cut} filler {filler:?} loaded {loaded:?}"
                    );
                }
            }
            copies[target] = new_bytes;
            record = next;
        }
        let (last, _) = load([&copies[0], &copies[1]]).unwrap();
        // The rejected staged image fell back to the confirmed version 2.
        assert_eq!(last.active, Slot::B);
        assert_eq!(last.slot(Slot::A).state, SlotState::Bad);
        assert_eq!(last.floor, 2);
    }

    /// `choose`, with the record it saved.
    fn chosen(record: &Record, check: &impl ImageCheck, previous: bool, disk: bool) -> (Result<Choice, [Refusal; 2]>, Option<Record>) {
        let mut saved = None;
        let choice = choose(record, check, previous, |next| {
            if disk {
                saved = Some(*next);
            }
            disk
        });
        (choice, saved)
    }

    #[test]
    fn an_update_that_never_proves_itself_gives_way_after_its_tries() {
        let mut record = stage(&Record::install(manifest(1)), manifest(2)).unwrap();
        for left in (0..DEFAULT_TRIES).rev() {
            let (choice, saved) = chosen(&record, &ALL, false, true);
            assert_eq!(choice, Ok(Choice { slot: Slot::B, trial: true, refused: None }));
            record = saved.expect("the try is counted before it starts");
            assert_eq!(record.slot(Slot::B).state, SlotState::Pending { tries: left });
        }
        let (choice, saved) = chosen(&record, &ALL, false, true);
        assert_eq!(choice, Ok(Choice { slot: Slot::A, trial: false, refused: Some(Refusal::OutOfTries) }));
        let record = saved.unwrap();
        assert_eq!((record.active, record.slot(Slot::B).state), (Slot::A, SlotState::Bad));
        assert_eq!(chosen(&record, &ALL, false, true), (Ok(Choice { slot: Slot::A, trial: false, refused: None }), None));
        assert_eq!(switch_back(&record), Err(PolicyError::NoPrevious));
    }

    #[test]
    fn without_a_disk_to_write_to_only_a_confirmed_slot_starts() {
        let installed = Record::install(manifest(1));
        let staged = stage(&installed, manifest(2)).unwrap();
        let old = Ok(Choice { slot: Slot::A, trial: false, refused: Some(Refusal::NotSaved) });
        assert_eq!(chosen(&staged, &ALL, false, false).0, old);
        // A refused image is named, saved or not.
        let refuses = Check(&[(Slot::B, 2)]);
        assert_eq!(chosen(&staged, &refuses, false, false).0, Ok(Choice { slot: Slot::A, trial: false, refused: Some(Refusal::ImageRejected) }));
        // Neither may start: nothing does.
        let neither = Check(&[(Slot::A, 1)]);
        assert_eq!(chosen(&staged, &neither, false, false).0, Err([Refusal::NotSaved; 2]));
        assert_eq!(chosen(&staged, &Check(&[(Slot::A, 1), (Slot::B, 2)]), false, true).0, Err([Refusal::ImageRejected; 2]));
        // A record that cannot count any further starts what is confirmed.
        let last = Record { generation: u32::MAX, ..staged };
        assert_eq!(chosen(&last, &ALL, false, true), (Ok(Choice { slot: Slot::A, trial: false, refused: Some(Refusal::RecordExhausted) }), None));
    }

    #[test]
    fn the_previous_version_is_started_once_or_from_now_on() {
        let staged = stage(&Record::install(manifest(1)), manifest(2)).unwrap();
        let previous = Ok(Choice { slot: Slot::A, trial: false, refused: None });
        assert_eq!(chosen(&staged, &ALL, true, true), (previous, None));
        // Without a confirmed one the menu's second entry is like the first.
        let first = Record::install(manifest(1));
        assert_eq!(chosen(&first, &ALL, true, true), (previous, None));
        let back = switch_back(&staged).unwrap();
        assert_eq!((back.active, back.generation), (Slot::A, staged.generation + 1));
        assert_eq!(chosen(&back, &ALL, true, true).0.unwrap().slot, Slot::A, "one on trial is not started unasked");
        assert_eq!(switch_back(&back).unwrap().active, Slot::B);
        assert_eq!(switch_back(&first), Err(PolicyError::NoPrevious));
        // Below the floor a confirmed update set, there is no way back.
        let confirmed = confirm(&staged, Slot::B).unwrap();
        assert_eq!(switch_back(&confirmed), Err(PolicyError::Rollback));
        assert_eq!(chosen(&confirmed, &ALL, true, true).0.unwrap().slot, Slot::B);
    }

    #[test]
    fn a_kernel_knows_its_slot_from_its_command_line() {
        for slot in [Slot::A, Slot::B] {
            assert_eq!(Slot::from_command_line(&format!("slot={}", slot.name())), Some((slot, false)));
            assert_eq!(Slot::from_command_line(&format!("slot={} trial", slot.name())), Some((slot, true)));
        }
        for other in ["", "slot=c", "slot=a ", "trial"] {
            assert_eq!(Slot::from_command_line(other), None);
        }
    }
}
