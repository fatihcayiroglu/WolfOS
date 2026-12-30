//! WolfVault (ADR-0524): one passphrase, and what is kept so that nobody who
//! has the disk can use it.
//!
//! Argon2id makes the private half of an X25519 pair of the passphrase. The
//! disk holds only the public half, the salt and the cost. So the machine can
//! seal something for the person without asking for anything, as when the
//! battery is empty, and only who types the passphrase opens it.
//!
//! The curve itself is the caller's. No allocation.

use crate::argon2id::{Argon2id, Cost};
use crate::blake2b::Blake2b;
use crate::recovery_key::{self, Spare};

pub const SALT: usize = 16;
pub const KEY: usize = 32;
/// The passphrase's shortest and longest, in bytes of UTF-8.
pub const SHORTEST: usize = 8;
pub const LONGEST: usize = 128;

/// Overwrite what is not to be found again.
pub fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    core::hint::black_box(bytes);
}

pub fn wipe_words(words: &mut [u64]) {
    words.fill(0);
    core::hint::black_box(words);
}

/// What is known of a passphrase without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub cost: Cost,
    pub salt: [u8; SALT],
    pub public: [u8; KEY],
    /// Whether a part of the key is in the machine's TPM (ADR-0525).
    pub chip: bool,
    /// Whether a recovery key opens it too (ADR-0528).
    pub spare: bool,
}

pub struct FileName([u8; 18]);
impl FileName {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0).unwrap_or("")
    }
}

/// The most memory a record may ask for: 256 MiB.
const MOST_BLOCKS: u32 = 256 << 10;
const MOST_PASSES: u32 = 16;

impl Record {
    pub const BYTES: usize = 1 + 4 + 1 + SALT + KEY;
    pub const TEXT: usize = 2 * Self::BYTES;

    /// What a machine with `mib` of memory can always spare again.
    pub const fn cost(mib: u64) -> Cost {
        Cost { blocks: if mib >= 1024 { 64 << 10 } else { 19 << 10 }, passes: 3 }
    }

    pub fn encode(&self) -> [u8; Self::BYTES] {
        let mut out = [0; Self::BYTES];
        out[0] = 1 + u8::from(self.chip) + 2 * u8::from(self.spare);
        out[1..5].copy_from_slice(&self.cost.blocks.to_le_bytes());
        out[5] = self.cost.passes as u8;
        out[6..6 + SALT].copy_from_slice(&self.salt);
        out[6 + SALT..].copy_from_slice(&self.public);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; Self::BYTES] = bytes.try_into().ok()?;
        let cost = Cost { blocks: u32::from_le_bytes(bytes[1..5].try_into().ok()?), passes: bytes[5].into() };
        let known = matches!(bytes[0], 1..=4) && Argon2id::takes(cost) && cost.blocks <= MOST_BLOCKS && cost.passes <= MOST_PASSES;
        known.then_some(Self { cost, salt: bytes[6..6 + SALT].try_into().ok()?, public: bytes[6 + SALT..].try_into().ok()?, chip: bytes[0] % 2 == 0, spare: bytes[0] > 2 })
    }

    /// The file with something that belongs to this passphrase, by its ending:
    /// another passphrase has another one, so that either is whole whenever the
    /// power goes.
    pub fn file(&self, ending: [u8; 3]) -> FileName {
        let mut name = *b"vault-00000000.---";
        for (pair, byte) in name[6..14].as_chunks_mut::<2>().0.iter_mut().zip(self.salt) {
            *pair = [byte >> 4, byte & 15].map(|digit| b"0123456789abcdef"[usize::from(digit)]);
        }
        name[15..].copy_from_slice(&ending);
        FileName(name)
    }

    /// As a line of `settings.conf` has it.
    pub fn text(&self) -> [u8; Self::TEXT] {
        let mut out = [0; Self::TEXT];
        for (pair, byte) in out.as_chunks_mut::<2>().0.iter_mut().zip(self.encode()) {
            *pair = [byte >> 4, byte & 15].map(|digit| b"0123456789abcdef"[usize::from(digit)]);
        }
        out
    }

    pub fn read(text: &[u8]) -> Option<Self> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        let mut bytes = [0; Self::BYTES];
        if text.len() != Self::TEXT {
            return None;
        }
        for (byte, pair) in bytes.iter_mut().zip(text.as_chunks::<2>().0) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Self::decode(&bytes)
    }
}

/// Keys for one sealed thing: of the curve's shared secret and of everything
/// that is said about the thing in the open, so that none of it can be
/// exchanged. `use_for` keeps keys for different uses apart. None if the
/// secret is one that anybody knows.
pub fn keys(use_for: &[u8], shared: &[u8; KEY], open: &[&[u8]]) -> Option<[u8; 64]> {
    if shared.iter().fold(0, |all, byte| all | byte) == 0 {
        return None;
    }
    let mut hash = Blake2b::new();
    for part in [b"WolfVault 1", use_for, shared].into_iter().chain(open.iter().copied()) {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    Some(hash.finish())
}

/// What the TPM asks for before it gives its part of the key, of what the
/// passphrase gave: it says nothing about the rest.
pub fn chip_password(phrase: &[u8; KEY]) -> Option<[u8; KEY]> {
    half(keys(b"TPM password", phrase, &[])?)
}

/// The private key of both parts: neither says anything without the other.
pub fn joined(phrase: &[u8; KEY], chip: &[u8; KEY]) -> Option<[u8; KEY]> {
    half(keys(b"passphrase and TPM", phrase, &[chip])?)
}

fn half(mut long: [u8; 64]) -> Option<[u8; KEY]> {
    let short = long.first_chunk::<KEY>().copied();
    wipe(&mut long);
    short
}

/// Whether two keys are the same, without telling by the time it takes.
pub(crate) fn same(one: &[u8; KEY], other: &[u8; KEY]) -> bool {
    core::hint::black_box(one.iter().zip(other).fold(0, |all, (a, b)| all | (a ^ b))) == 0
}

/// Where the other part of a new passphrase's key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// There is none.
    Nowhere,
    Tpm,
    /// The TPM, for a machine that starts as this one did (ADR-0539).
    TpmForThisStart,
}

/// Why the passphrase is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The desktop is locked.
    Unlock,
    /// There is a machine that hibernated; without the passphrase it is lost.
    Resume,
    /// A first passphrase, another one, or none any more.
    Set(Part),
    Replace(Part),
    Remove,
    /// A recovery key, in place of the one there may be.
    Spare,
}

/// What is to be typed now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Current,
    New,
    Again,
    /// The recovery key is on the screen, to be written down.
    Shown,
}

/// What the person is told besides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Nothing,
    Wrong,
    TooShort,
    Differs,
    /// Esc once more loses the machine that hibernated.
    Leaving,
    /// It could not be tried.
    Failed(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    None,
    /// To be drawn again.
    Changed,
    /// The person gave up what they had begun.
    Left,
}

/// What came of a try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Wrong,
    /// The passphrase was right.
    Open,
    /// It was, and the next thing is to be typed.
    Next,
    /// This is the new one.
    Keep(Record),
    /// There is to be none.
    Remove,
    /// A recovery key may be made: `show` takes it.
    Spare,
}

impl Purpose {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unlock => "unlock",
            Self::Resume => "resume",
            Self::Set(_) => "set",
            Self::Replace(_) => "replace",
            Self::Remove => "remove",
            Self::Spare => "recovery",
        }
    }
}

impl Verdict {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::Open => "open",
            Self::Next => "next",
            Self::Keep(_) => "kept",
            Self::Remove => "removed",
            Self::Spare => "right",
        }
    }
}

/// What is to be tried: Argon2id of `phrase`. Without a salt it is a new
/// passphrase, and salt and cost are the caller's to choose. With `chip` the
/// TPM has a part in it.
pub struct Work<'a> {
    pub phrase: &'a [u8],
    pub known: Option<(Cost, [u8; SALT])>,
    pub chip: bool,
    /// And a new part is bound to how the machine started.
    pub start: bool,
    /// The recovery key was typed: it is tried in place of a passphrase.
    pub spare: Option<Spare>,
}

/// The passphrase being asked for. It shows itself to nobody and is wiped as
/// soon as it was tried.
pub struct Asking {
    purpose: Purpose,
    stage: Stage,
    record: Option<Record>,
    typed: [u8; LONGEST],
    len: usize,
    first: [u8; LONGEST],
    first_len: usize,
    said: Said,
    wrong: u32,
    /// Seconds before which nothing is tried.
    until: u64,
    waits: bool,
    /// The right one was given, and the machine that hibernated is on its way.
    opened: bool,
    key: [u8; recovery_key::TEXT],
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.clear();
        wipe(&mut self.key);
        wipe(&mut self.first);
    }
}

/// So many wrong ones are free.
const FREE: u32 = 3;

impl Asking {
    /// None if there is no passphrase to ask for, or one already.
    pub fn new(purpose: Purpose, record: Option<Record>) -> Option<Self> {
        if matches!(purpose, Purpose::Set(_)) == record.is_some() {
            return None;
        }
        let stage = if record.is_some() { Stage::Current } else { Stage::New };
        Some(Self {
            purpose, stage, record, typed: [0; LONGEST], len: 0, first: [0; LONGEST], first_len: 0,
            said: Said::Nothing, wrong: 0, until: 0, waits: false, opened: false, key: [b' '; recovery_key::TEXT],
        })
    }

    pub const fn purpose(&self) -> Purpose {
        self.purpose
    }
    pub const fn stage(&self) -> Stage {
        self.stage
    }
    pub const fn said(&self) -> Said {
        self.said
    }
    /// Whether a passphrase is being tried, or was right and more follows.
    pub const fn busy(&self) -> bool {
        self.waits || self.opened
    }
    /// Whether what is on the screen is to be hidden from who does not know
    /// it: not when its owner sits there and changes it.
    pub const fn locks(&self) -> bool {
        matches!(self.purpose, Purpose::Unlock | Purpose::Resume)
    }
    /// Whether a recovery key would do as well.
    pub const fn spare(&self) -> bool {
        matches!(self.record, Some(Record { spare: true, .. }))
    }
    /// The recovery key, while it is to be shown.
    pub fn key(&self) -> Option<&str> {
        core::str::from_utf8(&self.key).ok().filter(|_| self.stage == Stage::Shown)
    }
    /// Show the recovery key that was made after `Verdict::Spare`.
    pub fn show(&mut self, spare: &Spare) {
        if self.purpose == Purpose::Spare {
            self.key = spare.text();
            self.stage = Stage::Shown;
        }
    }
    /// How many characters were typed.
    pub fn count(&self) -> usize {
        self.typed[..self.len].iter().filter(|&&byte| byte & 0xc0 != 0x80).count()
    }
    /// How often it was wrong, and until when the next try waits.
    pub const fn tries(&self) -> (u32, u64) {
        (self.wrong, self.until)
    }
    /// It is not asked for the first time.
    pub fn go_on_from(&mut self, tries: (u32, u64)) {
        (self.wrong, self.until) = tries;
    }

    /// The seconds until the next try, at `now`.
    pub const fn pause(&self, now: u64) -> u64 {
        self.until.saturating_sub(now)
    }

    fn clear(&mut self) {
        wipe(&mut self.typed);
        self.len = 0;
    }

    /// `text` was typed: whole characters. What does not fit is left out.
    pub fn write(&mut self, text: &str) -> Event {
        if self.busy() || self.stage == Stage::Shown || text.is_empty() || text.chars().any(char::is_control) || self.len + text.len() > LONGEST {
            return Event::None;
        }
        self.typed[self.len..self.len + text.len()].copy_from_slice(text.as_bytes());
        self.len += text.len();
        self.said = Said::Nothing;
        Event::Changed
    }

    pub fn back(&mut self) -> Event {
        if self.busy() || self.len == 0 {
            return Event::None;
        }
        loop {
            self.len -= 1;
            let byte = core::mem::take(&mut self.typed[self.len]);
            if byte & 0xc0 != 0x80 {
                return Event::Changed;
            }
        }
    }

    pub fn escape(&mut self) -> Event {
        // The only time the recovery key is seen is not ended by mistake.
        if self.busy() || self.stage == Stage::Shown {
            return Event::None;
        }
        let empty = self.len == 0;
        self.clear();
        match self.purpose {
            Purpose::Set(_) | Purpose::Replace(_) | Purpose::Remove | Purpose::Spare => Event::Left,
            Purpose::Resume if empty && self.said == Said::Leaving => Event::Left,
            Purpose::Resume if empty => {
                self.said = Said::Leaving;
                Event::Changed
            }
            Purpose::Unlock | Purpose::Resume => {
                self.said = Said::Nothing;
                Event::Changed
            }
        }
    }

    pub fn enter(&mut self, now: u64) -> Event {
        if self.stage == Stage::Shown {
            return Event::Left;
        }
        if self.busy() || self.len == 0 || self.pause(now) != 0 {
            return Event::None;
        }
        self.said = Said::Nothing;
        match self.stage {
            Stage::Shown => {}
            Stage::Current => self.waits = true,
            Stage::New if self.count() < SHORTEST => {
                self.said = Said::TooShort;
                self.clear();
            }
            Stage::New => {
                (self.first, self.first_len) = (self.typed, self.len);
                self.clear();
                self.stage = Stage::Again;
            }
            Stage::Again if self.first[..self.first_len] == self.typed[..self.len] => self.waits = true,
            Stage::Again => {
                self.said = Said::Differs;
                self.clear();
                wipe(&mut self.first);
                self.stage = Stage::New;
            }
        }
        Event::Changed
    }

    /// What is to be tried now, if anything is.
    pub fn work(&self) -> Option<Work<'_>> {
        let known = self.record.filter(|_| self.stage == Stage::Current).map(|record| (record.cost, record.salt));
        let part = match (self.record, self.purpose) {
            (Some(Record { chip: true, .. }), _) if known.is_some() => Part::Tpm,
            (_, Purpose::Set(part) | Purpose::Replace(part)) if known.is_none() => part,
            _ => Part::Nowhere,
        };
        let (chip, start) = (part != Part::Nowhere, part == Part::TpmForThisStart);
        let phrase = &self.typed[..self.len];
        let spare = if known.is_some() && self.spare() { Spare::read(phrase) } else { None };
        self.waits.then_some(Work { phrase, known, chip, start, spare })
    }

    /// It could not be tried: what was typed stays.
    pub fn failed(&mut self, why: &'static str) {
        (self.waits, self.said) = (false, Said::Failed(why));
    }

    /// The public key that came of the work, and what it was made with.
    pub fn answer(&mut self, made: Record, now: u64) -> Verdict {
        if !core::mem::take(&mut self.waits) {
            return Verdict::Wrong;
        }
        self.clear();
        wipe(&mut self.first);
        if self.stage == Stage::Again {
            return Verdict::Keep(made);
        }
        if !self.record.is_some_and(|record| same(&record.public, &made.public)) {
            self.said = Said::Wrong;
            self.wrong += 1;
            if self.wrong >= FREE {
                self.until = now + (5 << (self.wrong - FREE).min(4)).min(60);
            }
            return Verdict::Wrong;
        }
        match self.purpose {
            Purpose::Unlock => Verdict::Open,
            Purpose::Resume => {
                self.opened = true;
                Verdict::Open
            }
            Purpose::Remove => Verdict::Remove,
            Purpose::Spare => Verdict::Spare,
            Purpose::Set(_) | Purpose::Replace(_) => {
                self.stage = Stage::New;
                Verdict::Next
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: Record = Record { cost: Cost { blocks: 64, passes: 3 }, salt: [7; SALT], public: [9; KEY], chip: false, spare: false };
    const OTHER: Record = Record { public: [8; KEY], ..RECORD };

    #[test]
    fn both_parts_make_the_key_and_the_tpm_sees_neither() {
        let made = [joined(&[1; KEY], &[2; KEY]), joined(&[1; KEY], &[3; KEY]), joined(&[4; KEY], &[2; KEY]), chip_password(&[1; KEY]), chip_password(&[4; KEY]), Some([1; KEY]), Some([2; KEY])];
        for (n, one) in made.iter().enumerate() {
            assert!(one.is_some() && made[n + 1..].iter().all(|other| other != one), "{n}");
        }
        for (purpose, record, chip) in [
            (Purpose::Set(Part::Tpm), None, true), (Purpose::Set(Part::Nowhere), None, false), (Purpose::Unlock, Some(Record { chip: true, ..RECORD }), true),
            (Purpose::Replace(Part::Tpm), Some(RECORD), false), (Purpose::Replace(Part::Nowhere), Some(Record { chip: true, ..RECORD }), true),
        ] {
            let mut asking = Asking::new(purpose, record).unwrap();
            let try_it = |asking: &mut Asking| {
                asking.write("long enough");
                asking.enter(0);
                asking.work().map(|work| work.chip)
            };
            let first = try_it(&mut asking).or_else(|| try_it(&mut asking));
            assert_eq!(first, Some(chip), "{purpose:?}");
            if let Purpose::Replace(new) = purpose {
                assert_eq!(asking.answer(record.unwrap(), 0), Verdict::Next);
                try_it(&mut asking);
                assert_eq!(try_it(&mut asking), Some(new != Part::Nowhere));
            }
        }
        // Only a new part is bound: that of the old one is as it is.
        for (purpose, record) in [(Purpose::Set(Part::TpmForThisStart), None), (Purpose::Replace(Part::TpmForThisStart), Some(Record { chip: true, ..RECORD }))] {
            let mut asking = Asking::new(purpose, record).unwrap();
            for known in [true, false].into_iter().filter(|known| !known || record.is_some()) {
                for _ in 0..1 + usize::from(!known) {
                    asking.write("long enough");
                    asking.enter(0);
                }
                assert_eq!(asking.work().map(|work| (work.chip, work.start)), Some((true, !known)));
                if known {
                    asking.answer(record.unwrap(), 0);
                }
            }
        }
    }

    #[test]
    fn a_record_is_read_as_it_was_written_and_nothing_else_is() {
        let text = RECORD.text();
        assert_eq!(Record::read(&text), Some(RECORD));
        assert_eq!(Record::read(&text[..text.len() - 2]), None);
        let chip = Record { chip: true, ..RECORD };
        for (chip, spare) in [(true, false), (false, true), (true, true)] {
            let record = Record { chip, spare, ..RECORD };
            assert_eq!(Record::read(&record.text()), Some(record));
        }
        assert_eq!(chip.text()[..2], *b"02");
        for (at, byte) in [(0, b'1'), (0, b'x'), (1, b'0'), (1, b'5'), (10, b'f'), (11, b'0'), (3, b'1'), (8, b'f')] {
            let mut other = text;
            other[at] = byte;
            assert_eq!(Record::read(&other), None, "{at}");
        }
        assert!([256, 512, 1024, 65536].iter().all(|&mib| Argon2id::takes(Record::cost(mib)) && u64::from(Record::cost(mib).blocks) <= mib * 1024 / 8));
    }

    #[test]
    fn keys_depend_on_all_they_are_for() {
        let key = |name: &[u8], shared, open: &[&[u8]]| keys(name, &[shared; KEY], open);
        let one = key(b"a", 1, &[b"xy", b"z"]).unwrap();
        for other in [key(b"b", 1, &[b"xy", b"z"]), key(b"a", 2, &[b"xy", b"z"]), key(b"a", 1, &[b"x", b"yz"]), key(b"a", 1, &[b"xyz"])] {
            assert_ne!(other.unwrap(), one);
        }
        assert_eq!(key(b"a", 0, &[]), None);
    }

    fn typed(asking: &mut Asking, text: &str) -> Event {
        assert_eq!(asking.write(text), Event::Changed);
        asking.enter(100)
    }

    #[test]
    fn a_new_one_is_typed_twice() {
        assert!(Asking::new(Purpose::Set(Part::Nowhere), Some(RECORD)).is_none() && Asking::new(Purpose::Unlock, None).is_none());
        let mut asking = Asking::new(Purpose::Set(Part::Tpm), None).unwrap();
        typed(&mut asking, "şşşşşşş");
        assert_eq!((asking.said(), asking.stage(), asking.count()), (Said::TooShort, Stage::New, 0));
        typed(&mut asking, "a long one");
        assert_eq!(asking.stage(), Stage::Again);
        typed(&mut asking, "another one");
        assert_eq!((asking.said(), asking.stage()), (Said::Differs, Stage::New));
        typed(&mut asking, "şifre çok uzun");
        typed(&mut asking, "şifre çok uzun");
        let work = asking.work().unwrap();
        assert!(work.phrase == "şifre çok uzun".as_bytes() && work.known.is_none());
        assert_eq!((asking.write("x"), asking.back(), asking.escape(), asking.enter(100)), (Event::None, Event::None, Event::None, Event::None));
        assert_eq!(asking.answer(OTHER, 100), Verdict::Keep(OTHER));
        assert!(asking.typed == [0; LONGEST] && asking.first == [0; LONGEST]);
    }

    #[test]
    fn a_pause_goes_on_where_it_was() {
        let mut before = Asking::new(Purpose::Unlock, Some(RECORD)).unwrap();
        before.go_on_from((FREE - 1, 0));
        before.write("wrong one");
        before.enter(100);
        before.answer(Record { public: [7; KEY], ..RECORD }, 100);
        assert_eq!(before.tries(), (FREE, 105));
        let mut after = Asking::new(Purpose::Unlock, Some(RECORD)).unwrap();
        after.go_on_from(before.tries());
        assert_eq!((after.pause(101), after.enter(101)), (4, Event::None));
    }

    #[test]
    fn wrong_ones_cost_more_and_more_time() {
        let mut asking = Asking::new(Purpose::Unlock, Some(RECORD)).unwrap();
        let mut now = 100;
        for pause in [0, 0, 5, 10, 20, 40, 60, 60] {
            asking.write("wrong");
            assert_eq!(asking.enter(now), Event::Changed);
            assert_eq!(asking.work().unwrap().known, Some((RECORD.cost, RECORD.salt)));
            assert_eq!(asking.answer(OTHER, now), Verdict::Wrong);
            assert_eq!((asking.said(), asking.pause(now), asking.count()), (Said::Wrong, pause, 0));
            if pause != 0 {
                asking.write("right");
                assert_eq!(asking.enter(now + pause - 1), Event::None);
                assert_eq!(asking.escape(), Event::Changed);
            }
            now += pause;
        }
        asking.write("right");
        asking.enter(now);
        assert_eq!(asking.answer(RECORD, now), Verdict::Open);
        // Nothing was asked: no answer opens it.
        assert_eq!(asking.answer(RECORD, now), Verdict::Wrong);
    }

    #[test]
    fn only_what_was_begun_can_be_left() {
        let mut locked = Asking::new(Purpose::Unlock, Some(RECORD)).unwrap();
        locked.write("abc");
        assert_eq!([locked.escape(), locked.escape(), locked.escape()], [Event::Changed; 3]);
        let mut back = Asking::new(Purpose::Resume, Some(RECORD)).unwrap();
        back.write("abc");
        assert_eq!([back.escape(), back.escape(), back.escape()], [Event::Changed, Event::Changed, Event::Left]);
        let mut back = Asking::new(Purpose::Resume, Some(RECORD)).unwrap();
        back.escape();
        back.write("a");
        assert_eq!([back.escape(), back.escape()], [Event::Changed; 2]);
        // Once it is on its way nothing takes that back.
        back.write("right");
        back.enter(0);
        assert_eq!(back.answer(RECORD, 0), Verdict::Open);
        assert!(back.busy() && back.work().is_none());
        assert_eq!([back.write("x"), back.escape(), back.enter(0)], [Event::None; 3]);
        for purpose in [Purpose::Replace(Part::Tpm), Purpose::Remove] {
            assert_eq!(Asking::new(purpose, Some(RECORD)).unwrap().escape(), Event::Left);
        }
    }

    #[test]
    fn another_one_or_none_needs_the_present_one() {
        for (purpose, want) in [(Purpose::Replace(Part::Tpm), Verdict::Next), (Purpose::Remove, Verdict::Remove)] {
            let mut asking = Asking::new(purpose, Some(RECORD)).unwrap();
            asking.write("x");
            asking.enter(0);
            assert_eq!(asking.answer(OTHER, 0), Verdict::Wrong);
            asking.write("y");
            asking.enter(0);
            assert_eq!(asking.answer(RECORD, 0), want);
        }
    }

    #[test]
    fn a_recovery_key_is_shown_once_and_does_in_place_of_the_passphrase() {
        let spare = Spare::new([0x5a; recovery_key::KEY]);
        let text = spare.text();
        let text = core::str::from_utf8(&text).unwrap();
        let mut asking = Asking::new(Purpose::Spare, Some(RECORD)).unwrap();
        asking.show(&spare);
        assert!(asking.key() == Some(text));
        let mut asking = Asking::new(Purpose::Spare, Some(RECORD)).unwrap();
        typed(&mut asking, text);
        // There is none yet: it is a passphrase like any other.
        assert!(asking.work().unwrap().spare.is_none() && asking.key().is_none());
        assert_eq!(asking.answer(RECORD, 100), Verdict::Spare);
        asking.show(&spare);
        assert_eq!((asking.write("x"), asking.escape(), asking.enter(100)), (Event::None, Event::None, Event::Left));
        assert_eq!(asking.key(), Some(text));
        let with = Record { spare: true, ..RECORD };
        for purpose in [Purpose::Unlock, Purpose::Resume, Purpose::Replace(Part::Nowhere), Purpose::Remove, Purpose::Spare] {
            let mut asking = Asking::new(purpose, Some(with)).unwrap();
            typed(&mut asking, text);
            assert!(asking.work().unwrap().spare == Some(Spare::new([0x5a; recovery_key::KEY])));
            assert_ne!(asking.answer(RECORD, 100), Verdict::Wrong);
            asking.show(&spare);
            assert_eq!(asking.key().is_some(), purpose == Purpose::Spare);
        }
        let mut asking = Asking::new(Purpose::Unlock, Some(with)).unwrap();
        typed(&mut asking, "a passphrase");
        assert!(asking.work().unwrap().spare.is_none());
    }

    #[test]
    fn a_letter_is_taken_back_whole() {
        let mut asking = Asking::new(Purpose::Unlock, Some(RECORD)).unwrap();
        asking.write("aş€");
        assert_eq!((asking.count(), asking.back(), asking.back(), asking.count()), (3, Event::Changed, Event::Changed, 1));
        assert_eq!((asking.back(), asking.back()), (Event::Changed, Event::None));
        assert_eq!(asking.write("\u{8}"), Event::None);
        assert_eq!(asking.write(&"x".repeat(LONGEST)), Event::Changed);
        assert_eq!(asking.write("x"), Event::None);
        asking.enter(0);
        asking.failed("not_enough_free_memory");
        assert_eq!((asking.busy(), asking.count(), asking.said()), (false, LONGEST, Said::Failed("not_enough_free_memory")));
    }
}
