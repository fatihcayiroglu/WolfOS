//! Files and names only their person can read (ADR-0534).
//!
//! An entry carries the number of whose it is, with whose keys its name and
//! contents are turned. A block of contents is turned as a whole, with its
//! number on the volume, and the entry's checksum is of what lies on the disk: so
//! anybody can check a volume, and nobody learns more than sizes, dates and
//! which entries lie in one folder.
//!
//! What has to be read before a passphrase can be typed stays as it is:
//! `kept_open` says what that is.

use super::{
    Disk, ENTRY_BYTES, Entry, Error, HEAD, MAX_DEPTH, Root, SLOTS, Step, Table, VolumeOf, clear_records, directory_index, lookup,
    named, names, put_file, valid_name,
};
use wolfos_model::file_seal::{Cipher, PIECE};

/// What becomes of the files of whoever is here.
#[derive(Clone, Copy, Default)]
pub enum Seal {
    /// They are written as they are.
    #[default]
    None,
    /// They are sealed, and nobody has given the keys: nothing is written but
    /// what stays open.
    Locked,
    /// These are the keys; with `new`, what is written is sealed.
    Keys { cipher: &'static dyn Cipher, new: bool },
}

/// How the names of sealed entries begin while they can't be read.
const LOCKED: &[u8; 7] = b"locked-";
const LOCKED_BYTES: usize = LOCKED.len() + 16;
/// Blocks one step of `erase` writes.
const ERASED: u64 = 256;

impl Root {
    /// The number that stands for whoever is here in what is theirs.
    const fn tag(&self) -> u16 {
        self.id + 1
    }

    fn cipher(&self) -> Option<&'static dyn Cipher> {
        if let Seal::Keys { cipher, .. } = self.seal { Some(cipher) } else { None }
    }

    /// What turns something of `tag`: nothing if it is not sealed.
    pub(super) fn opens(&self, tag: u16) -> Result<Option<&'static dyn Cipher>, Error> {
        match (tag, self.cipher()) {
            (0, _) => Ok(None),
            (tag, Some(cipher)) if tag == self.tag() => Ok(Some(cipher)),
            _ => Err(Error::Locked),
        }
    }

    /// The tag of contents that are written from now on.
    pub(super) const fn new_tag(&self) -> u16 {
        if let Seal::Keys { new: true, .. } = self.seal { self.tag() } else { 0 }
    }

    /// How `name` in `parent` stands there if it is sealed.
    pub(super) fn sealed_name(&self, parent: u16, name: &str) -> Option<names::Text> {
        let mut entry = named(name, parent);
        turn_name(self.cipher()?, &mut entry, true);
        Some(entry.name)
    }

    /// Whether the entry in `raw`, which is sealed, is the one called `name`;
    /// `sealed` is that name as it would stand there.
    pub(super) fn is_called<const FILES: usize>(&self, entries: &Table<FILES>, raw: &[u8; ENTRY_BYTES], name: &str, sealed: Option<&names::Text>) -> bool {
        match sealed {
            Some(sealed) if Entry::tag_of(raw) == self.tag() => names::is(entries, raw, sealed),
            _ => name.len() == LOCKED_BYTES && name.as_bytes() == locked(raw),
        }
    }
}

/// Seal the name of `entry`, or open it. Of a long one the head is sealed with
/// a checksum of the rest mixed in, and the rest with what comes of the sealed
/// head: so all of what stands there depends on all of the name.
fn turn_name(cipher: &dyn Cipher, entry: &mut Entry, seal: bool) {
    let parent = entry.parent;
    let end = HEAD + usize::from(entry.name_len).saturating_sub(HEAD).next_multiple_of(names::PART);
    let (head, rest) = entry.name[..end].split_at_mut(HEAD);
    let Ok(head) = <&mut [u8; HEAD]>::try_from(head) else { return };
    let sum = |head: &mut [u8; HEAD], rest: &[u8]| {
        for (at, half) in head.as_chunks_mut().0.iter_mut().enumerate().filter(|_| !rest.is_empty()) {
            cipher.mix_text(parent, at as u8, rest, half);
        }
    };
    let cover = |head: &[u8; HEAD], rest: &mut [u8]| {
        for (at, piece) in rest.chunks_mut(PIECE).enumerate() {
            let mut pad = [0; PIECE];
            cipher.mix_text(parent, 2 + at as u8, head, &mut pad);
            piece.iter_mut().zip(pad).for_each(|(byte, pad)| *byte ^= pad);
        }
    };
    if seal {
        sum(head, rest);
        cipher.name(parent, head, true);
        cover(head, rest);
        entry.name_len = end as u16;
    } else {
        cover(head, rest);
        cipher.name(parent, head, false);
        sum(head, rest);
        entry.name_len = names::length(&entry.name);
    }
}

/// What a name nobody here can read is called: always the same.
fn locked(raw: &[u8]) -> [u8; LOCKED_BYTES] {
    let mut out = [0; LOCKED_BYTES];
    let (start, digits) = out.split_at_mut(LOCKED.len());
    start.copy_from_slice(LOCKED);
    for (pair, byte) in digits.as_chunks_mut::<2>().0.iter_mut().zip(raw) {
        *pair = [byte >> 4, byte & 15].map(|digit| b"0123456789abcdef"[usize::from(digit)]);
    }
    out
}

/// Whether `name` in `parent` is never sealed: what a start reads before
/// anybody typed a passphrase, and in the owner's tree what is other people's.
fn kept_open<const FILES: usize>(entries: &Table<FILES>, root: Root, parent: u16, name: &str) -> bool {
    let owner = root.id == 0;
    if parent == root.id {
        return matches!(name, "settings.conf" | "people.conf") || name.starts_with("vault-") || (owner && name == "people");
    }
    let mut above = parent;
    for _ in 0..MAX_DEPTH {
        let Some(folder) = directory_index(entries, above).map(|index| entries.get(index)) else { return false };
        if folder.parent == 0 {
            return owner && folder.tag == 0 && folder.name() == "people";
        }
        above = folder.parent;
    }
    false
}

/// A new entry called `name` in `parent`, sealed if it is to be.
pub(super) fn new_entry<const FILES: usize>(entries: &Table<FILES>, root: Root, name: &str, parent: u16) -> Result<Entry, Error> {
    let tag = match root.seal {
        Seal::None => 0,
        _ if kept_open(entries, root, parent, name) => 0,
        Seal::Locked => return Err(Error::Locked),
        Seal::Keys { .. } => root.new_tag(),
    };
    entry_as(root, tag, name, parent)
}

/// An entry for contents of `tag` that are there already, called `name` now.
pub(super) fn entry_for<const FILES: usize>(entries: &Table<FILES>, root: Root, tag: u16, name: &str, parent: u16) -> Result<Entry, Error> {
    if tag != 0 && kept_open(entries, root, parent, name) {
        return Err(Error::Locked);
    }
    let new = new_entry(entries, root, name, parent)?;
    if new.tag == tag { Ok(new) } else { entry_as(root, tag, name, parent) }
}

fn entry_as(root: Root, tag: u16, name: &str, parent: u16) -> Result<Entry, Error> {
    let mut entry = named(name, parent);
    if let Some(cipher) = root.opens(tag)? {
        turn_name(cipher, &mut entry, true);
        entry.tag = tag;
    }
    Ok(entry)
}

/// The work of sealing, or opening, what is there (`VolumeOf::turn`).
#[derive(Default)]
pub struct Turning {
    slot: usize,
    /// The file it is at, as it was when it began with it.
    file: Option<[u8; ENTRY_BYTES]>,
    /// Entries that were turned, and that could not be.
    pub turned: u32,
    pub left: u32,
}

impl<const FILES: usize> VolumeOf<FILES> {
    /// What becomes of the files of whoever is here, until the root changes.
    pub fn set_seal(&mut self, seal: Seal) {
        self.root.seal = seal;
    }

    /// The keys that were given.
    #[cfg(wolfos_desktop)]
    pub fn cipher(&self) -> Option<&'static dyn Cipher> {
        self.root.cipher()
    }

    /// Whether anything of whoever is here is sealed.
    #[cfg(test)]
    fn has_sealed(&self) -> bool {
        self.entries.iter().any(|entry| entry.tag == self.root.tag())
    }

    /// `entry` of the table with the name it has for whoever is here.
    pub(super) fn opened(&self, entry: Entry) -> Entry {
        let mut entry = names::whole(&self.entries, entry);
        if entry.tag == 0 {
            return entry;
        }
        let there = entry.name;
        if let Ok(Some(cipher)) = self.root.opens(entry.tag) {
            turn_name(cipher, &mut entry, false);
            if valid_name(entry.name()) {
                return entry;
            }
        }
        entry.name.fill(0);
        entry.name[..LOCKED_BYTES].copy_from_slice(&locked(&there));
        entry.name_len = LOCKED_BYTES as u16;
        entry
    }

    /// Whether the entry in `slot` is, or is below, what whoever is here sees.
    fn within(&self, slot: usize) -> bool {
        let mut above = self.entries.get(slot).parent;
        for _ in 0..MAX_DEPTH {
            if above == self.root.id {
                return true;
            }
            let Some(index) = directory_index(&self.entries, above) else { return false };
            above = self.entries.get(index).parent;
        }
        false
    }

    /// The tag `entry` should have, if it is another.
    fn wrong_tag(&self, slot: usize) -> Option<u16> {
        let entry = self.entries.get(slot);
        if !entry.used() || !(entry.tag == 0 || entry.tag == self.root.tag()) || !self.within(slot) {
            return None;
        }
        let open = kept_open(&self.entries, self.root, entry.parent, self.opened(entry).name());
        let tag = if open { 0 } else { self.root.new_tag() };
        (tag != entry.tag).then_some(tag)
    }

    /// Whether `turn` has anything to do.
    pub fn to_turn(&self) -> bool {
        (0..FILES).any(|slot| self.wrong_tag(slot).is_some())
    }

    /// Go on with sealing what whoever is here has, or with opening it, as
    /// `Seal::Keys::new` says, without waiting for the disk. `ids` are two numbers
    /// for what is held meanwhile. A file is written anew, so there has to be
    /// room for it once more; one that is damaged, or has no room, is left as
    /// it is.
    pub fn turn(&mut self, dev: &mut impl Disk, scratch: &mut [u8], who: u64, ids: (u64, u64), work: &mut Turning) -> Result<Step, Error> {
        self.usable(scratch)?;
        if self.root.cipher().is_none() {
            return Err(Error::Locked);
        }
        let Some((slot, tag)) = (work.slot..FILES).find_map(|slot| Some((slot, self.wrong_tag(slot)?))) else {
            self.stop_turning(ids, work);
            return Ok(Step::Done);
        };
        if work.slot != slot || work.file.is_some_and(|file| file != self.entries.0[slot]) {
            self.stop_turning(ids, work);
        }
        work.slot = slot;
        let step = self.turn_one(dev, scratch, who, ids, work, tag);
        match step {
            Ok(Step::Done) => work.turned += 1,
            Err(Error::NoSpace | Error::TooFragmented | Error::Corrupt | Error::DirectoryFull) => work.left += 1,
            other => return other,
        }
        self.stop_turning(ids, work);
        work.slot += 1;
        Ok(Step::Went)
    }

    /// Hold nothing for `work` any more.
    pub fn stop_turning(&mut self, ids: (u64, u64), work: &mut Turning) {
        work.file = None;
        self.let_go(ids.0);
        self.let_go(ids.1);
    }

    fn turn_one(&mut self, dev: &mut impl Disk, scratch: &mut [u8], who: u64, (from, to): (u64, u64), work: &mut Turning, tag: u16) -> Result<Step, Error> {
        let slot = work.slot;
        let old = self.entries.get(slot);
        if !old.dir {
            if work.file.is_none() {
                // Every place is taken: programs have files open.
                if self.hold_at(from, slot).is_err_and(|why| why == Error::DirectoryFull) || self.draft_as(to, tag).is_err() {
                    self.stop_turning((from, to), work);
                    return Ok(Step::Waits);
                }
                work.file = Some(self.entries.0[slot]);
            }
            match self.copy_part(dev, scratch, who, from, to)? {
                Step::Done => {}
                step => return Ok(step),
            }
        }
        if !dev.ready(who, self.room(0), &|_| {}) {
            return Ok(Step::Waits);
        }
        let opened = self.opened(old);
        let entry = entry_as(self.root, tag, opened.name(), old.parent)?;
        self.change(dev, scratch, |volume, before, _, _| {
            if old.dir {
                let mut edit = volume.edit(before);
                names::clear(&mut edit, slot);
                names::put(&mut edit, slot, &Entry { name: entry.name, name_len: entry.name_len, tag, ..old })?;
            } else {
                let (crc, runs) = volume.drafted(to)?;
                clear_records(&mut volume.edit(before), slot);
                put_file(&mut volume.edit(before), slot, Entry { size: old.size, crc, date: old.date, ..entry }, runs.as_slice())?;
            }
            Ok(None)
        })?;
        Ok(Step::Done)
    }

    /// Write zeros over blocks nothing uses, from `from` on, some at a time
    /// and without waiting for the disk: what was there before it was sealed is
    /// gone then. So is the state before the last change.
    pub fn erase(&mut self, dev: &mut impl Disk, scratch: &mut [u8], who: u64, from: &mut u64) -> Result<Step, Error> {
        self.usable(scratch)?;
        let Some((first, count)) = self.next_free(None, (*from).max(SLOTS)) else { return Ok(Step::Done) };
        let count = count.min(ERASED);
        if !dev.ready(who, count as usize + 1, &|_| {}) {
            return Ok(Step::Waits);
        }
        scratch.fill(0);
        for lba in first..first + count {
            dev.write(lba, scratch)?;
        }
        dev.flush()?;
        *from = first + count;
        Ok(Step::Went)
    }

    /// The slot of what is called `name` in `parent`.
    pub(super) fn slot_of(&self, parent: u16, name: &str) -> Option<usize> {
        lookup(&self.entries, self.root, parent, name)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Mem, fresh, pattern};
    use super::super::{Check, SEALED, Volume, u32_at};
    use super::*;
    use std::collections::BTreeMap;
    use std::format;
    use std::string::{String, ToString};
    use std::vec::Vec;

    const BS: usize = 512;

    /// No cipher, but what goes wrong with a block or a name in another place
    /// or with other keys goes wrong here too.
    struct Turned(u8);
    impl Turned {
        fn pad(&self, place: u64, at: usize) -> u8 {
            (place as u8).wrapping_mul(29).wrapping_add((at as u8).wrapping_mul(7)).wrapping_add(self.0) | 0x80
        }
    }
    impl Cipher for Turned {
        fn block(&self, lba: u64, bytes: &mut [u8], _seal: bool) {
            assert_eq!(bytes.len(), BS, "a block is turned as a whole");
            bytes.iter_mut().enumerate().for_each(|(at, byte)| *byte ^= self.pad(lba, at));
        }
        fn name(&self, parent: u16, name: &mut [u8; HEAD], _seal: bool) {
            name.iter_mut().enumerate().for_each(|(at, byte)| *byte ^= self.pad(u64::from(parent) + 1, at));
        }
        fn mix_text(&self, parent: u16, place: u8, text: &[u8], into: &mut [u8; PIECE]) {
            let sum = text.iter().fold(u64::from(parent) + u64::from(place), |sum, &byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
            into.iter_mut().enumerate().for_each(|(at, byte)| *byte ^= self.pad(sum >> (at % 8), at));
        }
    }
    static OWNER: Turned = Turned(1);
    static ADA: Turned = Turned(77);

    const KEYS: Seal = Seal::Keys { cipher: &OWNER, new: true };
    const OPENING: Seal = Seal::Keys { cipher: &OWNER, new: false };

    fn everything(volume: &Volume, dev: &mut Mem) -> BTreeMap<String, Option<Vec<u8>>> {
        let (mut path, mut scratch) = ([0; super::super::PATH_BYTES], [0; BS]);
        volume.entries().filter_map(|entry| {
            let path = volume.path(&entry, &mut path)?.to_string();
            let mut out = std::vec![0; entry.size as usize];
            let contents = (!entry.is_dir()).then(|| {
                assert_eq!(volume.read(dev, &mut scratch, &path, &mut out), Ok(out.len()), "{path}");
                out
            });
            Some((path, contents))
        }).collect()
    }

    fn holds(dev: &Mem, text: &[u8]) -> bool {
        dev.bytes.windows(text.len()).any(|part| part == text)
    }

    /// A volume with a little of everything, all of it readable.
    fn furnished() -> (Mem, Volume, Vec<u8>) {
        let (mut dev, mut volume, mut scratch) = fresh(600);
        volume.date_changes(Some(1_800_000_000));
        for folder in ["letters", "letters/old", "people", "people/ada"] {
            volume.mkdir(&mut dev, &mut scratch, folder).unwrap();
        }
        for (path, len) in [("settings.conf", 90), ("vault-01020304.tpm", 40), ("empty", 0), ("letters/one", 512), ("letters/old/two", 513), ("large", 70_001), ("people/ada/hers", 700)] {
            volume.write(&mut dev, &mut scratch, path, &[b"READABLE", &pattern(len, len as u8)[..]].concat()[if len == 0 { 8 } else { 0 }..]).unwrap();
        }
        (dev, volume, scratch)
    }

    fn turn_all(volume: &mut Volume, dev: &mut Mem, scratch: &mut [u8]) -> Result<Turning, Error> {
        let mut work = Turning::default();
        for _ in 0..10_000 {
            if volume.turn(dev, scratch, 5, (91, 92), &mut work)? == Step::Done {
                return Ok(work);
            }
        }
        panic!("it never ends");
    }

    fn erase_all(volume: &mut Volume, dev: &mut Mem, scratch: &mut [u8]) {
        let mut from = 0;
        while volume.erase(dev, scratch, 5, &mut from).unwrap() != Step::Done {}
    }

    #[test]
    fn what_is_written_with_keys_is_not_on_the_disk_to_be_read() {
        let (mut dev, mut volume, mut scratch) = fresh(200);
        volume.set_seal(KEYS);
        let data = [&b"dear diary"[..], &pattern(1500, 3)].concat();
        volume.mkdir(&mut dev, &mut scratch, "private").unwrap();
        volume.write(&mut dev, &mut scratch, "private/diary.txt", &data).unwrap();
        volume.write(&mut dev, &mut scratch, "settings.conf", b"layout=us").unwrap();
        assert!(!holds(&dev, b"dear diary") && !holds(&dev, b"diary.txt") && !holds(&dev, b"private"));
        assert!(holds(&dev, b"settings.conf") && holds(&dev, b"layout=us"));
        let mut out = [0; 2000];
        assert_eq!(volume.read(&mut dev, &mut scratch, "private/diary.txt", &mut out), Ok(1510));
        assert!(out[..1510] == data);
        let mut begin = [0; 20];
        for (path, begins) in [("private/diary.txt", &data[..20]), ("settings.conf", b"layout=us")] {
            let len = volume.begins(&mut dev, &mut scratch, path, &mut begin).unwrap();
            assert_eq!(&begin[..len], begins);
        }
        assert_eq!(volume.begins(&mut dev, &mut scratch, "private", &mut begin), Err(Error::IsADirectory));

        // Without the keys it is there, but not what it is.
        let mut locked = Volume::mount(&mut dev, &mut scratch).unwrap();
        for seal in [Seal::None, Seal::Locked, Seal::Keys { cipher: &ADA, new: true }] {
            locked.set_seal(seal);
            assert!(locked.has_sealed());
            // Other keys give no name, or one that is none.
            if !matches!(seal, Seal::Keys { .. }) {
                assert_eq!(locked.find("private"), None);
                let folder = locked.children(0).find(|entry| entry.is_dir()).unwrap();
                assert!(folder.name().starts_with("locked-") && locked.find(folder.name()) == Some(folder));
                let file = locked.children(folder.id().unwrap()).next().unwrap();
                let path = format!("{}/{}", folder.name(), file.name());
                assert_eq!(locked.read(&mut dev, &mut scratch, &path, &mut out), Err(Error::Locked));
                assert_eq!(locked.hold(3, &path), Err(Error::Locked));
                assert_eq!(locked.rename(&mut dev, &mut scratch, &path, "mine"), Err(Error::Locked));
            }
            assert_eq!(locked.read(&mut dev, &mut scratch, "settings.conf", &mut out), Ok(9));
            // Anybody can see whether it is whole.
            assert_eq!(locked.verify(&mut dev, &mut scratch, |_, _| {}).unwrap().bad, 0);
            let mut check = Check::new();
            while locked.check(&mut dev, &mut scratch, &mut check).unwrap() != Step::Done {}
            assert_eq!((check.verified.files, check.verified.bad), (2, 0));
        }
        locked.set_seal(Seal::Locked);
        assert_eq!(locked.write(&mut dev, &mut scratch, "new", b"1"), Err(Error::Locked));
        assert_eq!(locked.mkdir(&mut dev, &mut scratch, "new"), Err(Error::Locked));
        locked.write(&mut dev, &mut scratch, "settings.conf", b"layout=tr").unwrap();
        locked.set_seal(KEYS);
        assert_eq!(locked.read(&mut dev, &mut scratch, "private/diary.txt", &mut out), Ok(1510));

        // A bit that changed is found.
        let first = locked.find("private/diary.txt").unwrap().first as usize;
        dev.bytes[first * BS + 100] ^= 4;
        assert_eq!(locked.read(&mut dev, &mut scratch, "private/diary.txt", &mut out), Err(Error::Corrupt));
    }

    #[test]
    fn all_there_is_can_be_sealed_erased_and_opened_again() {
        let (mut dev, mut volume, mut scratch) = furnished();
        let before = everything(&volume, &mut dev);
        volume.set_seal(KEYS);
        assert!(volume.to_turn() && !volume.has_sealed());
        let work = turn_all(&mut volume, &mut dev, &mut scratch).unwrap();
        assert_eq!((work.turned, work.left), (6, 0));
        assert!(!volume.to_turn() && volume.has_sealed() && everything(&volume, &mut dev) == before);
        assert_eq!(volume.find("letters").unwrap().date(), Some(1_800_000_000));
        assert_eq!(volume.find("large").unwrap().date(), Some(1_800_000_000));
        // What it was lies there still, until it is erased.
        let readable = |dev: &Mem| dev.bytes.windows(8).filter(|part| *part == b"READABLE").count();
        assert!(readable(&dev) > 3);
        erase_all(&mut volume, &mut dev, &mut scratch);
        assert!(!holds(&dev, b"letters") && !holds(&dev, b"two"));
        assert_eq!(readable(&dev), 3, "settings, the TPM's part and what is hers");
        for path in ["settings.conf", "people", "people/ada", "people/ada/hers"] {
            assert_eq!(volume.find(path).unwrap().tag, 0, "{path}");
        }
        let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        volume.set_seal(OPENING);
        assert!(everything(&volume, &mut dev) == before);
        assert_eq!(turn_all(&mut volume, &mut dev, &mut scratch).unwrap().turned, 6);
        let volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert!(!volume.has_sealed() && everything(&volume, &mut dev) == before);
    }

    #[test]
    fn everybody_s_files_are_sealed_for_them_alone() {
        let (mut dev, mut volume, mut scratch) = furnished();
        volume.enter("people/ada").unwrap();
        volume.set_seal(Seal::Keys { cipher: &ADA, new: true });
        volume.write(&mut dev, &mut scratch, "settings.conf", b"hers").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "people").unwrap();
        turn_all(&mut volume, &mut dev, &mut scratch).unwrap();
        assert_eq!((volume.find("hers").unwrap().tag == 0, volume.find("people").unwrap().tag == 0, volume.find("settings.conf").unwrap().tag), (false, false, 0));

        volume.enter("").unwrap();
        volume.set_seal(KEYS);
        turn_all(&mut volume, &mut dev, &mut scratch).unwrap();
        assert_eq!(volume.find("people/ada/hers"), None);
        let id = volume.find("people/ada").unwrap().id().unwrap();
        let hers = volume.children(id).find(|entry| entry.size == 708).unwrap();
        let path = format!("people/ada/{}", hers.name());
        let mut out = [0; 800];
        assert_eq!(volume.read(&mut dev, &mut scratch, &path, &mut out), Err(Error::Locked));
        assert_eq!(volume.copy(&mut dev, &mut scratch, &path, "stolen"), Err(Error::Locked));
        // What the owner puts there is for her to read, and to seal. What is
        // sealed already can't be moved there, only copied.
        volume.write(&mut dev, &mut scratch, "people/ada/present", b"for you").unwrap();
        assert_eq!(volume.rename(&mut dev, &mut scratch, "large", "people/ada/large"), Err(Error::Locked));
        volume.copy(&mut dev, &mut scratch, "large", "people/ada/large").unwrap();
        // Her folder goes to the owner's trash, whose name is sealed, and back.
        volume.mkdir(&mut dev, &mut scratch, "trash").unwrap();
        volume.rename(&mut dev, &mut scratch, "people/ada", "trash/ada").unwrap();
        assert_ne!(volume.find("trash/ada").unwrap().tag, 0);
        volume.rename(&mut dev, &mut scratch, "trash/ada", "people/ada").unwrap();
        assert_eq!(volume.find("people/ada").unwrap().tag, 0);

        volume.enter("people/ada").unwrap();
        volume.set_seal(Seal::Keys { cipher: &ADA, new: true });
        assert_eq!(turn_all(&mut volume, &mut dev, &mut scratch).unwrap().turned, 2);
        assert_eq!(volume.read(&mut dev, &mut scratch, "hers", &mut out), Ok(708));
        assert_eq!(volume.read(&mut dev, &mut scratch, "present", &mut out), Ok(7));
        assert_eq!(volume.read(&mut dev, &mut scratch, "large", &mut [0; 70_009]), Ok(70_009));
        // The owner can remove what can't be read.
        volume.enter("").unwrap();
        volume.set_seal(KEYS);
        volume.remove(&mut dev, &mut scratch, &path).unwrap();
        Volume::mount(&mut dev, &mut scratch).unwrap();
    }

    /// Whatever is done, with and without keys the same comes of it.
    #[test]
    fn a_sealed_volume_does_what_an_open_one_does() {
        let mut volumes = [Seal::None, KEYS].map(|seal| {
            let (dev, mut volume, scratch) = fresh(400);
            volume.set_seal(seal);
            (dev, volume, scratch)
        });
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut roll = |most: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % most
        };
        let names = ["a", "b", "c", "box", "box/a", "box/d", "box/in", "box/in/a", "exactly-thirty-two-bytes-of-name", "settings.conf",
            "exactly-thirty-two-bytes-of-name and one more", &"n".repeat(255), &std::format!("box/{}", "n".repeat(88)), &std::format!("{}/in it", "n".repeat(255))];
        for step in 0..900 {
            let (what, from, to, len) = (roll(9), names[roll(14) as usize], names[roll(14) as usize], roll(3000) as usize);
            let done = volumes.each_mut().map(|(dev, volume, scratch)| match what {
                0..=2 => volume.write(dev, scratch, from, &pattern(len, step as u8)),
                3 => volume.mkdir(dev, scratch, from),
                4 => volume.remove(dev, scratch, from),
                5 | 6 => volume.rename(dev, scratch, from, to),
                7 => volume.copy(dev, scratch, from, to),
                _ => volume.draft(1).and_then(|()| {
                    pattern(len, 9).chunks(2 * BS).try_for_each(|part| volume.append(dev, scratch, 1, part))?;
                    let done = volume.finish(dev, scratch, 1, from);
                    volume.let_go(1);
                    done
                }),
            });
            // Both have room; which file may not lie where the start needs it
            // is the one thing that differs.
            if done[0] == Ok(()) && done[1] == Err(Error::Locked) {
                assert!(matches!(what, 5 | 6 | 8) && [from, to].contains(&"settings.conf"));
                volumes[0].1.set_seal(Seal::None);
                let (dev, volume, scratch) = &mut volumes[1];
                let mut out = [0; 3000];
                if what == 8 {
                    volume.write(dev, scratch, from, &pattern(len, 9)).unwrap();
                } else {
                    let read = volume.read(dev, scratch, from, &mut out).unwrap();
                    volume.write(dev, scratch, to, &out[..read]).unwrap();
                    volume.remove(dev, scratch, from).unwrap();
                }
            } else {
                assert_eq!(done[0], done[1], "step {step}: {what} {from} {to}");
            }
            if step % 7 == 0 {
                let seen = volumes.each_mut().map(|(dev, volume, _)| everything(volume, dev));
                assert!(seen[0] == seen[1], "step {step}");
                let (dev, volume, scratch) = &mut volumes[1];
                *volume = Volume::mount(dev, scratch).unwrap();
                volume.set_seal(KEYS);
            }
        }
    }

    #[test]
    fn power_cut_at_every_write_of_sealing_loses_nothing() {
        let (dev, mut volume, mut scratch) = furnished();
        let before = everything(&volume, &mut dev.clone());
        volume.set_seal(KEYS);
        let mut cut = 0;
        loop {
            let mut dev = dev.clone();
            let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
            volume.set_seal(KEYS);
            dev.writes_left = Some(cut);
            let result = turn_all(&mut volume, &mut dev, &mut scratch);
            // Where a file is copied many blocks wait together, which nothing
            // names yet: then all are lost, or none.
            let backs = if dev.pending.len() <= 8 { dev.outcomes() } else {
                let mut lost = dev.clone();
                for (lba, old) in lost.pending.drain(..).rev() {
                    let at = lba as usize * BS;
                    lost.bytes[at..at + BS].copy_from_slice(&old);
                }
                std::vec![dev.clone(), lost]
            };
            for mut back in backs {
                back.writes_left = None;
                let mut volume = Volume::mount(&mut back, &mut scratch).unwrap();
                volume.set_seal(KEYS);
                assert!(everything(&volume, &mut back) == before, "cut at {cut}");
            }
            if let Ok(work) = result {
                assert_eq!((work.turned, work.left), (6, 0));
                break;
            }
            cut += 1;
        }
        assert!(cut > 150);
    }

    #[test]
    fn a_file_that_changes_while_it_is_sealed_is_begun_again_and_a_damaged_one_left() {
        let (mut dev, mut volume, mut scratch) = furnished();
        volume.set_seal(KEYS);
        let damaged = volume.find("letters/one").unwrap().first as usize;
        dev.bytes[damaged * BS] ^= 1;
        let mut work = Turning::default();
        while volume.find("large").is_some_and(|large| large.tag == 0) && work.file.is_none_or(|file| Entry::parse(&file).size != 70_009) {
            volume.turn(&mut dev, &mut scratch, 5, (91, 92), &mut work).unwrap();
        }
        assert!(work.file.is_some());
        volume.write(&mut dev, &mut scratch, "large", b"another").unwrap();
        while volume.turn(&mut dev, &mut scratch, 5, (91, 92), &mut work).unwrap() != Step::Done {}
        assert_eq!((work.turned, work.left), (4, 1), "`large` was sealed when it was written");
        let mut out = [0; 600];
        assert_eq!(volume.read(&mut dev, &mut scratch, "large", &mut out), Ok(7));
        assert_eq!(volume.read(&mut dev, &mut scratch, "letters/one", &mut out), Err(Error::Corrupt));
        assert_eq!(volume.holds.iter().filter(|hold| hold.runs().count() != 0).count(), 0);
    }

    #[test]
    fn without_room_a_file_stays_as_it_is() {
        let (mut dev, mut volume, mut scratch) = fresh(100);
        volume.write(&mut dev, &mut scratch, "half", &pattern(60 * BS, 1)).unwrap();
        volume.write(&mut dev, &mut scratch, "little", b"1").unwrap();
        volume.set_seal(KEYS);
        let work = turn_all(&mut volume, &mut dev, &mut scratch).unwrap();
        assert_eq!((work.turned, work.left), (1, 1));
        assert_eq!(volume.read(&mut dev, &mut scratch, "half", &mut [0; 60 * BS]), Ok(60 * BS));
        assert!(volume.to_turn());
    }

    #[test]
    fn older_kernels_find_no_state_they_could_mount() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "plain", b"1").unwrap();
        volume.set_seal(KEYS);
        volume.write(&mut dev, &mut scratch, "secret", b"2").unwrap();
        for slot in 0..2 {
            let at = slot * BS;
            assert_ne!(u32_at(&dev.bytes[at..at + BS], 20) & SEALED, 0, "slot {slot}");
        }
        // With the last one gone they can again.
        volume.remove(&mut dev, &mut scratch, "secret").unwrap();
        let words = [0, BS].map(|at| u32_at(&dev.bytes[at..at + BS], 20) & SEALED);
        assert!(words.contains(&0));
    }
}
