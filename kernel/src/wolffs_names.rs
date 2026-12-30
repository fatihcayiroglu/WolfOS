//! Long names (ADR-0564). An entry has the first `HEAD` bytes of its name; the
//! rest is in up to `MORE_RECORDS` name records, slots of the directory like any
//! other. The entry says in which slot the first of them is, and each where the
//! next is, so that a name is read without a look at the whole directory.
//!
//! A record: whose it is, which of them it is, the slot of the next and one,
//! or 0, then its part of the name with zeros behind the end.

use super::{ENTRY_BYTES, Entry, HEAD, Table, valid_name};
#[cfg(any(test, wolffs_writer))]
use super::{Error, Slots};

pub(super) const PART: usize = 56;
/// Where a record's part of the name begins.
const FROM: usize = 6;
pub(super) const MORE_RECORDS: usize = 4;
/// Bytes that hold every name and the zeros behind it.
pub(super) const TEXT: usize = HEAD + MORE_RECORDS * PART;
pub(super) type Text = [u8; TEXT];
const _: () = assert!(super::NAME_BYTES < TEXT && FROM + PART == 62);

/// A name as `Text`.
pub(super) fn text(name: &str) -> Text {
    let mut out = [0; TEXT];
    let len = name.len().min(TEXT);
    out[..len].copy_from_slice(&name.as_bytes()[..len]);
    out
}

/// How many bytes there are up to the first zero.
pub(super) fn length(text: &[u8]) -> u16 {
    text.iter().position(|&byte| byte == 0).unwrap_or(text.len()) as u16
}

/// How many records a name of `len` bytes needs.
fn records(len: u16) -> usize {
    usize::from(len).saturating_sub(HEAD).div_ceil(PART)
}

fn u16_at(raw: &[u8; ENTRY_BYTES], at: usize) -> u16 {
    u16::from_le_bytes([raw[at], raw[at + 1]])
}

/// The slot of an entry's first name record, and one.
pub(super) fn more_of(raw: &[u8]) -> u16 {
    u16::from_le_bytes([raw[38], raw[39]])
}

/// The records of the name whose first is said to be `more`, in order.
fn chain<const FILES: usize>(entries: &Table<FILES>, more: u16) -> impl Iterator<Item = &[u8; ENTRY_BYTES]> {
    let record = move |more: u16| entries.0.get(usize::from(more).checked_sub(1)?).filter(|raw| Entry::kind_of(*raw) == 3);
    core::iter::successors(record(more), move |raw| record(u16_at(raw, 4))).take(MORE_RECORDS)
}

/// Whether the entry in `raw` has exactly this name, as it stands there.
pub(super) fn is<const FILES: usize>(entries: &Table<FILES>, raw: &[u8; ENTRY_BYTES], text: &Text) -> bool {
    if raw[..HEAD] != text[..HEAD] {
        return false;
    }
    let mut parts = chain(entries, more_of(raw));
    text[HEAD..].chunks(PART).all(|part| match parts.next() {
        Some(record) => record[FROM..FROM + PART] == *part,
        None => part.iter().all(|&byte| byte == 0),
    })
}

/// `entry` with all of its name, as it stands there.
pub(super) fn whole<const FILES: usize>(entries: &Table<FILES>, mut entry: Entry) -> Entry {
    if entry.more == 0 {
        return entry;
    }
    let mut len = HEAD;
    for (part, record) in entry.name[HEAD..].chunks_mut(PART).zip(chain(entries, entry.more)) {
        part.copy_from_slice(&record[FROM..FROM + PART]);
        len += PART;
    }
    // Of a sealed one nobody can tell where it ends before it is opened.
    entry.name_len = if entry.tag == 0 { length(&entry.name) } else { len as u16 };
    entry
}

/// Put `entry` at `index`, and what of its name does not fit there in the
/// lowest free slots. What was there before has no name records any more.
#[cfg(any(test, wolffs_writer))]
pub(super) fn put(entries: &mut impl Slots, index: usize, entry: &Entry) -> Result<(), Error> {
    // First, so that the slot is no free one.
    entries.set(index, &Entry { more: 0, ..*entry });
    let count = records(entry.name_len);
    if count == 0 {
        return Ok(());
    }
    entries.spelled();
    let mut more = 0u16;
    for (at, part) in entry.name[HEAD..].chunks(PART).enumerate().take(count).rev() {
        let mut raw = [0; ENTRY_BYTES];
        raw[..2].copy_from_slice(&(index as u16).to_le_bytes());
        raw[2] = at as u8;
        raw[4..6].copy_from_slice(&more.to_le_bytes());
        raw[FROM..FROM + PART].copy_from_slice(part);
        raw[62] = 3;
        let slot = entries.free_slot()?;
        entries.put_at(slot, &raw);
        more = slot as u16 + 1;
    }
    entries.set(index, &Entry { more, ..*entry });
    Ok(())
}

/// Free the name records of the entry at `index`, which is to get another name.
#[cfg(any(test, wolffs_writer))]
pub(super) fn clear(entries: &mut impl Slots, index: usize) {
    let mut more = more_of(&entries.raw_at(index));
    for _ in 0..MORE_RECORDS {
        let Some(slot) = usize::from(more).checked_sub(1) else { return };
        more = u16_at(&entries.raw_at(slot), 4);
        entries.set(slot, &Entry::EMPTY);
    }
}

/// Whether every name record belongs to one name that needs it, and every
/// name that is not sealed is one. How many records there are.
pub(super) fn sound<const FILES: usize>(entries: &Table<FILES>) -> Option<usize> {
    let mut named = 0;
    for (slot, raw) in entries.raw().iter().enumerate().filter(|(_, raw)| Entry::kind_of(*raw) < 2 && more_of(*raw) != 0) {
        let entry = whole(entries, Entry::parse(raw));
        let mut more = more_of(raw);
        for (at, record) in chain(entries, more).enumerate() {
            if usize::from(u16_at(record, 0)) != slot || usize::from(record[2]) != at || record[3] != 0 {
                return None;
            }
            more = u16_at(record, 4);
            named += 1;
        }
        // One that goes on where nothing is, or in too many.
        if more != 0 {
            return None;
        }
        if entry.tag == 0 {
            let end = usize::from(entry.name_len);
            let used = chain(entries, entry.more).count();
            if !valid_name(entry.name()) || records(entry.name_len) != used || entry.name[end..].iter().any(|&byte| byte != 0) {
                return None;
            }
        }
    }
    let all = entries.raw().iter().filter(|raw| Entry::kind_of(*raw) == 3).count();
    (named == all).then_some(all)
}

/// The order of two names as they stand there.
pub(super) fn order<const FILES: usize>(entries: &Table<FILES>, a: &[u8; ENTRY_BYTES], b: &[u8; ENTRY_BYTES]) -> core::cmp::Ordering {
    let rest = |raw| chain(entries, more_of(raw)).map(|record| &record[FROM..FROM + PART]);
    a[..HEAD].cmp(&b[..HEAD]).then_with(|| rest(a).cmp(rest(b)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Mem, fresh, power_cut_through_a_seal, snapshot};
    use super::super::{FEW_NAMES, NAME_BYTES, SLOTS, SPELLED, Super, Volume, u32_at};
    use super::*;
    use std::{format, string::String, vec, vec::Vec};

    /// The generation a kernel from before ADR-0564 would mount: it takes
    /// `SPELLED` for a part of the length.
    fn short_names_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        let blocks = (dev.bytes.len() / 512) as u64;
        (0..SLOTS as usize).filter_map(|slot| {
            let raw = &dev.bytes[slot * 512..][..512];
            (u32_at(raw, 20) & SPELLED == 0).then(|| Super::read(raw, 512, blocks, super::super::MAX_FILES)).flatten()
        }).map(|found| found.generation).max()
    }

    fn records_in(volume: &Volume) -> usize {
        volume.entries.raw().iter().filter(|raw| Entry::kind_of(*raw) == 3).count()
    }

    #[test]
    fn a_name_of_every_length_is_kept_found_and_given_back() {
        let (mut dev, mut volume, mut scratch) = fresh(200);
        volume.mkdir(&mut dev, &mut scratch, "in").unwrap();
        let mut last = String::from("in/first");
        volume.write(&mut dev, &mut scratch, &last, b"what is in it").unwrap();
        for len in 1..=NAME_BYTES {
            // Only the last letter tells it from another one there.
            let name = format!("in/{}b", "a".repeat(len - 1));
            let other = format!("in/{}c", "a".repeat(len - 1));
            volume.rename(&mut dev, &mut scratch, &last, &name).unwrap();
            assert_eq!(records_in(&volume), records(len as u16), "{len}");
            volume.write(&mut dev, &mut scratch, &other, b"").unwrap();
            assert!(volume.find(&last).is_none());
            if len % 5 == 0 || len > 250 {
                let read = Volume::mount(&mut dev, &mut scratch).unwrap();
                assert_eq!(read.entries, volume.entries);
                volume = read;
            }
            let (mut out, mut path) = ([0; 32], [0; 600]);
            assert_eq!(volume.read(&mut dev, &mut scratch, &name, &mut out), Ok(13));
            let found = volume.find(&name).unwrap();
            assert_eq!((found.name(), volume.path(&found, &mut path)), (&name[3..], Some(&name[..])));
            assert_eq!(volume.entries().filter(|entry| entry.name() == &other[3..]).count(), 1);
            volume.remove(&mut dev, &mut scratch, &other).unwrap();
            last = name;
        }
        volume.remove(&mut dev, &mut scratch, &last).unwrap();
        assert_eq!((records_in(&volume), volume.entries().count()), (0, 1));
    }

    #[test]
    fn older_kernels_never_mount_a_long_name_or_a_deep_path() {
        let long = "n".repeat(255);
        let deep = |depth: usize| vec!["d"; depth].join("/");
        let nested = |depth: usize| move |dev: &mut Mem, volume: &mut Volume, scratch: &mut [u8]| {
            (1..=depth).for_each(|depth| volume.mkdir(dev, scratch, &deep(depth)).unwrap());
        };
        let writes = power_cut_through_a_seal(nested(1), |dev, volume, scratch| volume.write(dev, scratch, &format!("d/{long}"), b"1"), short_names_kernel_mounts);
        assert!(writes >= 4);
        power_cut_through_a_seal(nested(1), |dev, volume, scratch| volume.rename(dev, scratch, "d", &long), short_names_kernel_mounts);
        power_cut_through_a_seal(nested(FEW_NAMES), |dev, volume, scratch| volume.mkdir(dev, scratch, &deep(FEW_NAMES + 1)), short_names_kernel_mounts);
        power_cut_through_a_seal(|dev, volume, scratch| {
            nested(FEW_NAMES)(dev, volume, scratch);
            volume.mkdir(dev, scratch, "e").unwrap();
        }, |dev, volume, scratch| volume.rename(dev, scratch, "e", &format!("{}/e", deep(FEW_NAMES))), short_names_kernel_mounts);
        // With the last of them gone they can again, once a kernel that has
        // looked at all of it makes a change.
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, &long, b"1").unwrap();
        volume.remove(&mut dev, &mut scratch, &long).unwrap();
        let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        volume.mkdir(&mut dev, &mut scratch, "short").unwrap();
        assert_eq!(short_names_kernel_mounts(&mut dev), Some(volume.generation()));
    }

    #[test]
    fn a_change_that_finds_no_slot_for_a_name_changes_nothing() {
        let (mut dev, mut volume, mut scratch) = fresh(400);
        let mut at = 0;
        let full = loop {
            let name = format!("{at:0>200}");
            if let Err(error) = volume.write(&mut dev, &mut scratch, &name, b"") {
                break error;
            }
            at += 1;
        };
        assert_eq!((full, at), (Error::DirectoryFull, super::super::MAX_FILES / 4));
        volume.remove(&mut dev, &mut scratch, &format!("{:0>200}", 3)).unwrap();
        // Room for four slots, and one with a name of 200 needs as many.
        volume.write(&mut dev, &mut scratch, "short", b"").unwrap();
        let before = snapshot(&mut dev);
        assert_eq!(volume.write(&mut dev, &mut scratch, &format!("{:0>200}", 3), b""), Err(Error::DirectoryFull));
        assert_eq!(volume.rename(&mut dev, &mut scratch, "short", &"s".repeat(255)), Err(Error::DirectoryFull));
        assert!(volume.find("short").is_some());
        volume.write(&mut dev, &mut scratch, "short", b"1").unwrap();
        assert_ne!(snapshot(&mut dev), before);
        assert_eq!(Volume::mount(&mut dev, &mut scratch).unwrap().entries, volume.entries);
    }

    #[test]
    fn a_volume_with_a_name_record_that_is_not_one_is_refused() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        for name in ["a".repeat(150), "b".repeat(255), "short".into()] {
            volume.write(&mut dev, &mut scratch, &name, b"1").unwrap();
        }
        let slots = |of: usize| {
            let mut more = more_of(&volume.entries.0[of]);
            core::iter::from_fn(|| {
                let slot = usize::from(more).checked_sub(1)?;
                more = u16_at(&volume.entries.0[slot], 4);
                Some(slot)
            }).collect::<Vec<_>>()
        };
        let index = |name: &str| volume.entries.raw().iter().position(|raw| Entry::kind_of(raw) == 0 && raw[..5] == *name.as_bytes()).unwrap();
        let (a, b, short) = (index("aaaaa"), index("bbbbb"), index("short"));
        let (of_a, of_b) = (slots(a), slots(b));
        assert_eq!((of_a.len(), of_b.len()), (3, 4));
        let mut sound = Vec::new();
        let mut broken = |what: &str, edit: &dyn Fn(&mut Table<{ super::super::MAX_FILES }>)| {
            let mut entries = volume.entries.clone();
            edit(&mut entries);
            sound.push((String::from(what), super::sound(&entries)));
        };
        let set = |entries: &mut Table<{ super::super::MAX_FILES }>, slot: usize, at: usize, bytes: &[u8]| {
            let mut raw = entries.0[slot];
            raw[at..at + bytes.len()].copy_from_slice(bytes);
            entries.put(slot, &raw);
        };
        let place = |slot: usize| (slot as u16 + 1).to_le_bytes();
        broken("whose it is", &|e| set(e, of_a[1], 0, &(b as u16).to_le_bytes()));
        broken("which it is", &|e| set(e, of_a[1], 2, &[2]));
        broken("the byte that is none", &|e| set(e, of_a[1], 3, &[1]));
        broken("a round of them", &|e| set(e, of_b[3], 4, &place(of_b[0])));
        broken("one that is left out", &|e| set(e, of_a[1], 4, &[0, 0]));
        broken("where nothing is", &|e| set(e, of_a[2], 4, &place(1000)));
        broken("outside of it", &|e| set(e, of_a[2], 4, &[255, 255]));
        broken("into another's", &|e| set(e, of_a[2], 4, &place(of_b[0])));
        broken("a file for a record", &|e| set(e, of_a[2], 4, &place(short)));
        broken("something behind the end", &|e| set(e, of_a[2], FROM + 40, b"x"));
        broken("an end in the middle", &|e| set(e, of_a[1], FROM + 3, &[0]));
        broken("no text", &|e| set(e, of_a[1], FROM + 3, &[255]));
        broken("a short name with more", &|e| set(e, short, 38, &place(of_a[0])));
        broken("an entry without its first", &|e| set(e, a, 38, &[0, 0]));
        broken("one of 256", &|e| set(e, of_b[3], FROM + PART - 1, b"b"));
        assert_eq!(super::sound(&volume.entries), Some(7));
        let last = sound.pop().unwrap();
        assert_eq!(last, ("one of 256".into(), None));
        for (what, sound) in sound {
            assert_eq!(sound, None, "{what}");
        }
    }
}
