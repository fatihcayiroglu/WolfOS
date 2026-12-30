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
    Named { at: u64, name: &'a str, add: i64, may_miss: bool },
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
    names(image, part(image.fixes.bind)?, false, with)?;
    names(image, part(image.fixes.lazy)?, true, with)?;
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

/// The address `by` behind the begin of a segment, which is counted with the
/// one that nothing may touch.
fn place(image: &Image, segment: u8, by: u64) -> Option<u64> {
    let first = usize::from(segment).checked_sub(1)?;
    image.segments.get(first)?.at.checked_add(by)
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

/// Lazy ones end each for itself.
fn names<'a>(image: &Image, words: &'a [u8], lazy: bool, with: &mut dyn FnMut(Fix<'a>)) -> Option<()> {
    let (mut words, mut at) = (Words(words), 0u64);
    let (mut name, mut add, mut may_miss) = ("", 0i64, false);
    while let Some(byte) = words.byte() {
        let low = u64::from(byte & 15);
        let (count, skip) = match byte >> 4 {
            0 if lazy => (0, 0),
            0 => return Some(()),
            // Whose it is: there is only one here that has all.
            1 | 3 => (0, 0),
            2 => {
                words.number()?;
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
            with(Fix::Named { at: fits(image, at)?, name, add, may_miss });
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
        let (may_miss, name, add) = if format == 3 {
            let word = word64(from, at)?;
            (word >> 16 & 1 != 0, (word >> 32) as usize, word64(from, at + 8)? as i64)
        } else {
            let word = word32(from, at)?;
            (word >> 8 & 1 != 0, (word >> 9) as usize, if format == 2 { i64::from(word32(from, at + 4)? as i32) } else { 0 })
        };
        Some((text(from, names.checked_add(name)?)?, add, may_miss))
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
                    let (name, add, may_miss) = import(value as usize & 0xff_ffff)?;
                    with(Fix::Named { at, name, add: add + (value >> 24 & 0xff) as i64, may_miss });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{
        parse,
        tests::{BASE, program},
    };
    use std::{format, string::String, vec, vec::Vec};

    const DATA: u64 = BASE + 4096;

    fn all(file: &[u8]) -> Option<Vec<String>> {
        let (image, mut found) = (parse(file).ok()?, Vec::new());
        each(&image, file, &mut |fix| {
            found.push(match fix {
                Fix::Moves { at } => format!("{:x} moves", at - BASE),
                Fix::Is { at, to, high } => format!("{:x} is {:x} {high:x}", at - BASE, to - BASE),
                Fix::Named { at, name, add, may_miss } => format!("{:x} {name}{add:+}{}", at - BASE, if may_miss { "?" } else { "" }),
            })
        })?;
        Some(found)
    }

    #[test]
    fn commands_are_followed() {
        let moves = [0x11, 0x22, 0x08, 0x52, 0x41, 0x71, 0x10, 0x80, 0x02, 0x08, 0x00];
        let mut names = vec![0x11, 0x40];
        names.extend(b"_one\0\x51\x72\x80\x01\x90\x41_two\0\x60\x7f\xa0\x08\xb1\xc0\x02\x08\x00");
        let lazy = b"\x72\x20\x11\x40_three\0\x90\0\x72\x28\x11\x40_four\0\x90\0\0";
        // Segment 2 is the data: 1 is the code, 0 what nothing may touch. An
        // unknown low half of 7 is of no matter.
        let found = all(&program(Some([&moves, &names, lazy]), b"", b"")).unwrap();
        assert_eq!(
            found,
            [
                "1008 moves", "1010 moves", "1020 moves", "1038 moves", "1048 moves", "1080 _one+0", "1088 _two-1?", "1098 _two-1?", "10a8 _two-1?", "10b8 _two-1?", "1020 _three+0",
                "1028 _four+0"
            ]
        );
        // Not outside of the program, and nothing unknown.
        assert_eq!(all(&program(Some([&[0x22, 0xf9, 0x3f, 0x51], b"", b""]), b"", b"")), None);
        assert_eq!(all(&program(Some([&[0x2f, 0, 0x51], b"", b""]), b"", b"")), None);
        assert_eq!(all(&program(Some([&[0xf0], b"", b""]), b"", b"")), None);
        assert_eq!(all(&program(Some([&[0x22, 0, 0x60, 0xff, 0xff, 0xff, 0xff, 0x7f], b"", b""]), b"", b"")), None);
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
        [1u32 | 1 << 9, 1 | 1 << 8 | 6 << 9].iter().for_each(|w| from.extend(w.to_le_bytes()));
        from.extend(b"\0_one\0_two\0");
        let target = if kind == 6 { 0x123 } else { BASE + 0x123 };
        let words = [0, target | 0x7f << 36 | 4 << 51, 0, 1 << 63 | 1 | 5 << 24 | 2 << 51, 1 << 63];
        (from, words.iter().flat_map(|w: &u64| w.to_le_bytes()).collect())
    }

    #[test]
    fn chains_are_followed() {
        for kind in [2, 6] {
            let (from, data) = chained(kind);
            assert_eq!(all(&program(None, &from, &data)).unwrap(), ["1008 is 123 7f", "1018 _two+5?", "1020 _one+0"]);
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
