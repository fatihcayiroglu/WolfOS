//! The records in which Windows' native calls tell of a folder's entries, and
//! of one file (ADR-0573).

use alloc::vec::Vec;

/// What is told of a file. Dates are Windows'.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    pub date: u64,
    pub size: u64,
    pub attributes: u32,
    pub number: u64,
}

/// Where a kind of FILE_*_INFORMATION has the name's length, the file's number
/// (0: it has none) and the name.
fn layout(class: u32) -> Option<[usize; 3]> {
    Some(match class {
        // Directory, FullDirectory, BothDirectory
        1 => [60, 0, 64],
        2 => [60, 0, 68],
        3 => [60, 0, 94],
        // Names: nothing but that
        12 => [8, 0, 12],
        // IdBothDirectory, IdFullDirectory
        37 => [60, 96, 104],
        38 => [60, 72, 80],
        _ => return None,
    })
}

/// One entry, without how far the next one is; none for another class.
pub fn entry(class: u32, name: &[u16], facts: &Facts) -> Option<Vec<u8>> {
    let [length, number, text] = layout(class)?;
    let mut all = alloc::vec![0; text];
    if length != 8 {
        for (at, value) in [(8, facts.date), (16, facts.date), (24, facts.date), (32, facts.date), (40, facts.size), (48, facts.size.next_multiple_of(4096))] {
            all[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        all[56..60].copy_from_slice(&facts.attributes.to_le_bytes());
    }
    all[length..length + 4].copy_from_slice(&(name.len() as u32 * 2).to_le_bytes());
    if number != 0 {
        all[number..number + 8].copy_from_slice(&facts.number.to_le_bytes());
    }
    all.extend(name.iter().flat_map(|unit| unit.to_le_bytes()));
    Some(all)
}

/// Entries one after the other, as many as there is room for.
pub struct Listing<'a> {
    room: &'a mut [u8],
    last: Option<usize>,
    end: usize,
}
impl<'a> Listing<'a> {
    pub fn new(room: &'a mut [u8]) -> Self {
        Self { room, last: None, end: 0 }
    }
    /// Whether there was room.
    pub fn add(&mut self, entry: &[u8]) -> bool {
        let at = self.end.next_multiple_of(8);
        let Some(to) = at.checked_add(entry.len()).and_then(|end| self.room.get_mut(at..end)) else { return false };
        to.copy_from_slice(entry);
        if let Some(last) = self.last {
            self.room[last..last + 4].copy_from_slice(&((at - last) as u32).to_le_bytes());
        }
        (self.last, self.end) = (Some(at), at + entry.len());
        true
    }
    pub fn bytes(&self) -> usize {
        self.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn each_kind_has_the_name_where_windows_has_it() {
        let facts = Facts { date: 7, size: 5000, attributes: 0x20, number: 99 };
        let name: Vec<u16> = "wolf".encode_utf16().collect();
        for (class, at) in [(1, 64), (2, 68), (3, 94), (12, 12), (37, 104), (38, 80)] {
            let one = entry(class, &name, &facts).unwrap();
            assert_eq!(one.len(), at + 8, "{class}");
            assert_eq!(one[at..at + 2], *b"w\0");
            assert_eq!(word(&one, if class == 12 { 8 } else { 60 }), 8);
            if class != 12 {
                assert_eq!((word(&one, 32), word(&one, 40), word(&one, 48), word(&one, 56)), (7, 5000, 8192, 0x20));
            }
        }
        assert_eq!(word(&entry(37, &name, &facts).unwrap(), 96), 99);
        assert_eq!(word(&entry(38, &name, &facts).unwrap(), 72), 99);
        assert!(entry(4, &name, &facts).is_none());
    }

    #[test]
    fn entries_say_how_far_the_next_one_is() {
        let mut room = [0xffu8; 60];
        let one = entry(12, &[65], &Facts::default()).unwrap();
        let mut all = Listing::new(&mut room);
        assert_eq!((0..5).filter(|_| all.add(&one)).count(), 3);
        // The end is that of the last name, not a multiple.
        assert_eq!(all.bytes(), 2 * 16 + 14);
        assert_eq!([0, 16, 32].map(|at| word(&room, at)), [16, 16, 0]);
    }
}
