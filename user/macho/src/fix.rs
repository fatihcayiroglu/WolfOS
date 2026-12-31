//! What has to be put right in a program's data: addresses that move with it,
//! and those of what it wants from others. Older programs say so in small
//! commands, newer ones in chains through the data itself.

use crate::{
    image::{Image, Part},
    text, word16, word32, word64,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fix<'a> {
    /// The address there moves as the program does.
    Moves { at: u64 },
    /// `to` as the file has it belongs there, moved; `high` is its first byte.
    Is { at: u64, to: u64, high: u8 },
    /// The address of what is called `name`, and `add` more.
    Named { at: u64, name: &'a str, add: i64, may_miss: bool, whose: Whose },
}

/// Who has something of a name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Whose {
    /// The one that asks: see [`own`].
    Own,
    /// A library by its number in the image's list, from 0 on.
    Library(usize),
    Program,
    /// The first that has it.
    Anyone,
    /// The same; and if nobody has, all is well as it is.
    Shared,
}
impl Whose {
    /// As it is said by a number, with the last ones below 0.
    fn of(number: i64) -> Option<Self> {
        Some(match number {
            0 => Self::Own,
            1.. => Self::Library(usize::try_from(number - 1).ok()?),
            -1 => Self::Program,
            // By name alone, and what all share.
            -3..=-2 => Self::Anyone,
            _ => return None,
        })
    }
}

struct Words<'a>(&'a [u8]);
impl<'a> Words<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }
    /// Seven bits a byte, the lowest first.
    fn number(&mut self) -> Option<u64> {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f).checked_shl(shift).unwrap_or(0);
            shift += 7;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
    }
    fn signed(&mut self) -> Option<i64> {
        let (mut value, mut shift) = (0i64, 0);
        loop {
            let byte = self.byte()?;
            value |= i64::from(byte & 0x7f).checked_shl(shift).unwrap_or(0);
            shift += 7;
            if byte & 0x80 == 0 {
                return Some(if byte & 0x40 != 0 && shift < 64 { value | -1 << shift } else { value });
            }
        }
    }
    fn text(&mut self) -> Option<&'a str> {
        let found = text(self.0, 0)?;
        self.0 = &self.0[found.len() + 1..];
        Some(found)
    }
}

/// Tell `with` all there is to do; `file` is the part for this processor. None
/// if the file is damaged. Every place told is in the program, eight bytes of it.
pub fn each<'a>(image: &Image, file: &'a [u8], with: &mut dyn FnMut(Fix<'a>)) -> Option<()> {
    let part = |(at, length): Part| file.get(at..at.checked_add(length)?);
    moves(image, part(image.fixes.rebase)?, with)?;
    names(image, part(image.fixes.bind)?, List::Now, with)?;
    names(image, part(image.fixes.lazy)?, List::Late, with)?;
    names(image, part(image.fixes.shared)?, List::Shared, with)?;
    chains(image, file, part(image.fixes.chains)?, with)
}

/// Whether there are eight bytes to write to.
fn fits(image: &Image, at: u64) -> Option<u64> {
    image.segments.iter().any(|s| at >= s.at && at.checked_add(8).is_some_and(|end| end <= s.at + s.size)).then_some(at)
}

/// How often one command is done: not more than there are places.
fn fair(image: &Image, count: u64) -> Option<u64> {
    (count <= (image.end - image.base) / 8).then_some(count)
}

/// The address `by` behind the begin of a segment, by its number in the file.
fn place(image: &Image, segment: u8, by: u64) -> Option<u64> {
    image.begins.get(usize::from(segment))?.checked_add(by)
}

fn moves<'a>(image: &Image, words: &[u8], with: &mut dyn FnMut(Fix<'a>)) -> Option<()> {
    let (mut words, mut at) = (Words(words), 0u64);
    while let Some(byte) = words.byte() {
        let low = u64::from(byte & 15);
        let (count, skip) = match byte >> 4 {
            0 => return Some(()),
            // Only addresses are for this processor.
            1 => (low == 1).then_some((0, 0))?,
            2 => {
                at = place(image, byte & 15, words.number()?)?;
                (0, 0)
            }
            3 => {
                at = at.wrapping_add(words.number()?);
                (0, 0)
            }
            4 => {
                at = at.wrapping_add(low * 8);
                (0, 0)
            }
            5 => (low, 0),
            6 => (words.number()?, 0),
            7 => (1, words.number()?),
            8 => (words.number()?, words.number()?),
            _ => return None,
        };
        for _ in 0..fair(image, count)? {
            with(Fix::Moves { at: fits(image, at)? });
            at = at.wrapping_add(8).wrapping_add(skip);
        }
    }
    Some(())
}

/// The three lists of names. Late ones end each for itself.
#[derive(Clone, Copy, PartialEq)]
enum List {
    Now,
    Late,
    Shared,
}
fn names<'a>(image: &Image, words: &'a [u8], list: List, with: &mut dyn FnMut(Fix<'a>)) -> Option<()> {
    let (mut words, mut at) = (Words(words), 0u64);
    let (mut name, mut add, mut may_miss) = ("", 0i64, false);
    let mut whose = if list == List::Shared { Whose::Shared } else { Whose::Own };
    while let Some(byte) = words.byte() {
        let low = u64::from(byte & 15);
        let (count, skip) = match byte >> 4 {
            0 if list == List::Late => (0, 0),
            0 => return Some(()),
            // Whose it is
            1 => {
                whose = Whose::of(low as i64)?;
                (0, 0)
            }
            2 => {
                whose = Whose::of(i64::try_from(words.number()?).ok()?)?;
                (0, 0)
            }
            3 => {
                whose = Whose::of(if low == 0 { 0 } else { low as i64 - 16 })?;
                (0, 0)
            }
            4 => {
                (name, may_miss) = (words.text()?, low & 1 != 0);
                (0, 0)
            }
            5 => (low == 1).then_some((0, 0))?,
            6 => {
                add = words.signed()?;
                (0, 0)
            }
            7 => {
                at = place(image, byte & 15, words.number()?)?;
                (0, 0)
            }
            8 => {
                at = at.wrapping_add(words.number()?);
                (0, 0)
            }
            9 => (1, 0),
            10 => (1, words.number()?),
            11 => (1, low * 8),
            12 => (words.number()?, words.number()?),
            _ => return None,
        };
        for _ in 0..fair(image, count)? {
            with(Fix::Named { at: fits(image, at)?, name, add, may_miss, whose });
            at = at.wrapping_add(8).wrapping_add(skip);
        }
    }
    Some(())
}

fn chains<'a>(image: &Image, file: &[u8], from: &'a [u8], with: &mut dyn FnMut(Fix<'a>)) -> Option<()> {
    if from.is_empty() {
        return Some(());
    }
    let word = |at: usize| word32(from, at).map(|w| w as usize);
    let (starts, imports, names, count, format) = (word(4)?, word(8)?, word(12)?, word(16)?, word(20)?);
    // What the names are packed with
    if word(24)? != 0 {
        return None;
    }
    let import = |n: usize| {
        let size = match format {
            1 => 4,
            2 => 8,
            3 => 16,
            _ => return None,
        };
        let at = imports.checked_add((n < count).then_some(n)?.checked_mul(size)?)?;
        // The last numbers of libraries are no libraries.
        let (whose, may_miss, name, add) = if format == 3 {
            let word = word64(from, at)?;
            (if word as u16 > 0xfff0 { i64::from(word as i16) } else { i64::from(word as u16) }, word >> 16 & 1 != 0, (word >> 32) as usize, word64(from, at + 8)? as i64)
        } else {
            let word = word32(from, at)?;
            (if word as u8 > 0xf0 { i64::from(word as i8) } else { i64::from(word as u8) }, word >> 8 & 1 != 0, (word >> 9) as usize, if format == 2 { i64::from(word32(from, at + 4)? as i32) } else { 0 })
        };
        Some((text(from, names.checked_add(name)?)?, add, may_miss, Whose::of(whose)?))
    };
    for n in 0..word(starts)? {
        let segment = word(starts.checked_add(4 + n * 4)?)?;
        if segment == 0 {
            continue;
        }
        let at = starts.checked_add(segment)?;
        let (page, kind, begin) = (u64::from(word16(from, at + 4)?), word16(from, at + 6)?, image.base.checked_add(word64(from, at + 8)?)?);
        // 2: addresses, 6: distances from the image's begin.
        if !matches!(kind, 2 | 6) {
            return None;
        }
        let holds = image.segments.iter().find(|s| (s.at..s.at + s.size).contains(&begin))?;
        for number in 0..word16(from, at + 20)? {
            let first = word16(from, at + 22 + usize::from(number) * 2)?;
            if first == 0xffff {
                continue;
            }
            let mut at = begin.checked_add(u64::from(number) * page)?.checked_add(first.into())?;
            loop {
                let behind = fits(image, at)?.checked_sub(holds.at)?;
                let value = word64(file, usize::try_from(holds.offset.checked_add(behind)?).ok()?)?;
                if value >> 63 != 0 {
                    let (name, add, may_miss, whose) = import(value as usize & 0xff_ffff)?;
                    with(Fix::Named { at, name, add: add + (value >> 24 & 0xff) as i64, may_miss, whose });
                } else {
                    let to = value & ((1 << 36) - 1);
                    with(Fix::Is { at, to: if kind == 6 { image.base.checked_add(to)? } else { to }, high: (value >> 36) as u8 });
                }
                match value >> 51 & 0xfff {
                    0 => break,
                    next => at += next * 4,
                }
            }
        }
    }
    Some(())
}

/// Where a name leads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Known<'a> {
    /// A distance from the image's begin.
    At(u64),
    /// Another library has it, by its number from 0 on, and maybe by another name.
    Of(usize, &'a str),
}

/// Where the image itself has something called `name`. `from` is a tree: each branch has
/// some of a name's letters.
pub fn own<'a>(from: &'a [u8], name: &'a str) -> Option<Known<'a>> {
    let (mut at, mut left) = (0, name.as_bytes());
    // Every branch has a letter, but for one: where a name is the begin of another, a branch
    // without letters may lead to its end.
    for _ in 0..=name.len() + 1 {
        let mut words = Words(from.get(at..)?);
        let size = usize::try_from(words.number()?).ok()?;
        if left.is_empty() && size != 0 {
            let mut words = Words(words.0.get(..size)?);
            // 8: another library's.
            let (flags, number) = (words.number()?, words.number()?);
            if flags & 8 == 0 {
                return Some(Known::At(number));
            }
            let other = words.text()?;
            return Some(Known::Of(usize::try_from(number).ok()?.checked_sub(1)?, if other.is_empty() { name } else { other }));
        }
        words.0 = words.0.get(size..)?;
        let count = words.byte()?;
        at = (0..count).find_map(|_| {
            let (letters, next) = (words.text()?, words.number()?);
            left = left.strip_prefix(letters.as_bytes()).filter(|_| !letters.is_empty() || left.is_empty())?;
            usize::try_from(next).ok()
        })?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{
        parse,
        tests::{BASE, program},
    };
    use std::{format, string::String, vec, vec::Vec};

    const DATA: u64 = BASE + 4096;

    #[test]
    fn a_name_may_be_the_begin_of_another() {
        // `ab` ends behind a branch without letters, and `abc` in the other.
        let tree = b"\0\x01ab\0\x06\0\x02\0\x0dc\0\x11\x02\0\x05\0\x02\0\x07\0";
        assert_eq!(["ab", "abc", "a", "abd"].map(|name| own(tree, name)), [Some(Known::At(5)), Some(Known::At(7)), None, None]);
    }

    fn all(file: &[u8]) -> Option<Vec<String>> {
        let (image, mut found) = (parse(file).ok()?, Vec::new());
        each(&image, file, &mut |fix| {
            found.push(match fix {
                Fix::Moves { at } => format!("{:x} moves", at - BASE),
                Fix::Is { at, to, high } => format!("{:x} is {:x} {high:x}", at - BASE, to - BASE),
                Fix::Named { at, name, add, may_miss, whose } => {
                    let whose = match whose {
                        Whose::Own => "!".into(),
                        Whose::Library(n) => format!("@{n}"),
                        Whose::Program => "*".into(),
                        Whose::Anyone => ".".into(),
                        Whose::Shared => "=".into(),
                    };
                    format!("{:x} {name}{add:+}{}{whose}", at - BASE, if may_miss { "?" } else { "" })
                }
            })
        })?;
        Some(found)
    }

    #[test]
    fn commands_are_followed() {
        let moves = [0x11, 0x22, 0x08, 0x52, 0x41, 0x71, 0x10, 0x80, 0x02, 0x08, 0x00];
        let mut names = vec![0x11, 0x40];
        names.extend(b"_one\0\x51\x72\x80\x01\x3e\x90\x20\x01\x41_two\0\x60\x7f\xa0\x08\xb1\xc0\x02\x08\x00");
        let lazy = b"\x72\x20\x11\x40_three\0\x90\0\x72\x28\x11\x40_four\0\x90\0\0";
        // Segment 2 is the data: 1 is the code, 0 what nothing may touch. An
        // unknown low half of 7 is of no matter.
        let found = all(&program(Some([&moves, &names, lazy]), b"", b"")).unwrap();
        assert_eq!(
            found,
            [
                "1008 moves", "1010 moves", "1020 moves", "1038 moves", "1048 moves", "1080 _one+0.", "1088 _two-1?@0", "1098 _two-1?@0", "10a8 _two-1?@0", "10b8 _two-1?@0", "1020 _three+0@0",
                "1028 _four+0@0"
            ]
        );
        // Not outside of the program, and nothing unknown.
        assert_eq!(all(&program(Some([&[0x22, 0xf9, 0x3f, 0x51], b"", b""]), b"", b"")), None);
        assert_eq!(all(&program(Some([&[0x2f, 0, 0x51], b"", b""]), b"", b"")), None);
        assert_eq!(all(&program(Some([&[0xf0], b"", b""]), b"", b"")), None);
        assert_eq!(all(&program(Some([&[0x22, 0, 0x60, 0xff, 0xff, 0xff, 0xff, 0x7f], b"", b""]), b"", b"")), None);
    }

    #[test]
    fn whose_a_name_is() {
        // Three lists: this one's own, the program's, anyone's, the 300th library's.
        let names = b"\x40_a\0\x72\x08\x30\x90\x3f\x90\x3d\x90\x20\xac\x02\x90\0";
        let found = all(&program(Some([b"", names, b""]), b"", b"")).unwrap();
        assert_eq!(found, ["1008 _a+0!", "1010 _a+0*", "1018 _a+0.", "1020 _a+0@299"]);
        assert_eq!(all(&program(Some([b"", b"\x40_a\0\x72\x08\x34\x90\0", b""]), b"", b"")), None);
    }

    fn chained(kind: u16) -> (Vec<u8>, Vec<u8>) {
        let mut from = Vec::new();
        // Version, starts, imports, names, how many, of which kind, unpacked.
        for word in [0u32, 28, 80, 88, 2, 1, 0, 3, 0, 0, 16] {
            from.extend(word.to_le_bytes());
        }
        // The data's: 26 bytes, pages of 4096, two of them.
        from.extend(26u32.to_le_bytes());
        [4096, kind].iter().for_each(|w| from.extend(w.to_le_bytes()));
        from.extend(4096u64.to_le_bytes());
        from.extend(0u32.to_le_bytes());
        [2u16, 8, 0xffff].iter().for_each(|w| from.extend(w.to_le_bytes()));
        from.resize(80, 0);
        [0xfdu32 | 1 << 9, 1 | 1 << 8 | 6 << 9].iter().for_each(|w| from.extend(w.to_le_bytes()));
        from.extend(b"\0_one\0_two\0");
        let target = if kind == 6 { 0x123 } else { BASE + 0x123 };
        let words = [0, target | 0x7f << 36 | 4 << 51, 0, 1 << 63 | 1 | 5 << 24 | 2 << 51, 1 << 63];
        (from, words.iter().flat_map(|w: &u64| w.to_le_bytes()).collect())
    }

    #[test]
    fn the_programs_own_names_are_found() {
        // "_ab" at 0x90, "_abc" is the second library's "_z", "_b" at 5.
        let tree = b"\0\x01_\0\x05\0\x02ab\0\x0eb\0\x1d\x03\0\x90\x01\x01c\0\x16\x05\x08\x02_z\0\0\x02\0\x05\0";
        assert_eq!(own(tree, "_ab"), Some(Known::At(0x90)));
        assert_eq!(own(tree, "_b"), Some(Known::At(5)));
        assert_eq!(own(tree, "_abc"), Some(Known::Of(1, "_z")));
        for none in ["", "_", "_a", "_abd", "_bb", "x"] {
            assert_eq!(own(tree, none), None, "{none}");
        }
        assert_eq!(own(b"", "_a"), None);
        for at in 0..tree.len() {
            for value in [0, 1, 5, 0x7f, 0xff] {
                let mut tree = *tree;
                tree[at] = value;
                for name in ["_ab", "_abc", "_b"] {
                    let _ = own(&tree, name);
                }
            }
        }
    }

    #[test]
    fn chains_are_followed() {
        for kind in [2, 6] {
            let (from, data) = chained(kind);
            assert_eq!(all(&program(None, &from, &data)).unwrap(), ["1008 is 123 7f", "1018 _two+5?@0", "1020 _one+0."]);
        }
        assert_eq!(DATA, BASE + 4096);
        let (from, data) = chained(1);
        assert_eq!(all(&program(None, &from, &data)), None);
    }

    #[test]
    fn damage_does_no_harm() {
        let (from, data) = chained(6);
        for at in 0..from.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut from = from.clone();
                from[at] = value;
                let _ = all(&program(None, &from, &data));
            }
        }
        for at in 0..data.len() {
            let mut data = data.clone();
            data[at] ^= 0xff;
            let _ = all(&program(None, &from, &data));
        }
    }
}
