//! ELF files of Linux programs and their libraries, for x86-64.
//!
//! Every number is checked against the file before it is used.

use alloc::vec::Vec;

use crate::{PAGE, space, up};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wrong {
    /// Not an ELF file at all.
    NotElf,
    /// For another processor, or 32 bits.
    Processor,
    /// It runs at one address only, where there is no room for it.
    Fixed,
    /// Not a program or library: an object file, or a memory dump.
    Kind,
    /// Memory that is written and executed at once.
    WritesCode,
    /// Its numbers don't fit each other or the file.
    Damaged,
}

impl Wrong {
    pub const fn text(self) -> &'static str {
        match self {
            Self::NotElf => "it is not a program",
            Self::Processor => "it is for another processor",
            Self::Fixed => "it can only run at an address that WolfOS does not have for it",
            Self::Kind => "it is not a program that can be started",
            Self::WritesCode => "it wants memory that is both written and executed",
            Self::Damaged => "it is damaged",
        }
    }
}

/// A part of the file in memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Segment {
    pub at: u64,
    pub size: u64,
    pub offset: u64,
    pub stored: u64,
    /// `space::READ` and so on.
    pub prot: u8,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Image {
    pub entry: u64,
    /// It is where it says and nowhere else; others may be placed anywhere.
    pub fixed: bool,
    /// Where its program headers are in memory, and how many.
    pub headers: u64,
    pub count: u64,
    pub segments: Vec<Segment>,
    /// Where the name of its interpreter is in the file, without its zero.
    pub interpreter: Option<(u64, u64)>,
    /// The end of its last segment, rounded up to a page.
    pub end: u64,
}

pub const HEADER: usize = 64;
const PROGRAM_HEADER: usize = 56;
/// More than any program has.
const MOST_HEADERS: usize = 64;
/// How much of the beginning of a file `parse` may want.
pub const HEAD: usize = 64 * 1024;
const LOAD: u32 = 1;
const DYNAMIC: u32 = 2;
const INTERP: u32 = 3;
const PHDR: u32 = 6;

fn word(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at.checked_add(8)?)?.try_into().ok()?))
}
fn half(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn short(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

/// What a file of `length` bytes that begins with `head` is.
pub fn parse(head: &[u8], length: u64) -> Result<Image, Wrong> {
    if head.get(..4) != Some(b"\x7fELF") {
        return Err(Wrong::NotElf);
    }
    let damaged = Wrong::Damaged;
    // 64 bits, little endian, x86-64
    if head.get(4..6).ok_or(damaged)? != [2, 1] || short(head, 18).ok_or(damaged)? != 62 {
        return Err(Wrong::Processor);
    }
    let fixed = match short(head, 16).ok_or(damaged)? {
        3 => false,
        2 => true,
        _ => return Err(Wrong::Kind),
    };
    let entry = word(head, 24).ok_or(damaged)?;
    let table = word(head, 32).ok_or(damaged)?;
    let count = short(head, 56).ok_or(damaged)?;
    if usize::from(short(head, 54).ok_or(damaged)?) != PROGRAM_HEADER || count == 0 || usize::from(count) > MOST_HEADERS {
        return Err(damaged);
    }
    let start = usize::try_from(table).map_err(|_| damaged)?;
    let bytes = head.get(start..start.checked_add(usize::from(count) * PROGRAM_HEADER).ok_or(damaged)?).ok_or(damaged)?;
    let mut image = Image { entry, fixed, count: count.into(), ..Image::default() };
    let mut last = 0;
    for header in bytes.chunks_exact(PROGRAM_HEADER) {
        let get = |at| word(header, at).ok_or(damaged);
        let (offset, at, stored, size) = (get(8)?, get(16)?, get(32)?, get(40)?);
        match half(header, 0).ok_or(damaged)? {
            LOAD => {
                if size == 0 {
                    continue;
                }
                let flags = half(header, 4).ok_or(damaged)?;
                let end = at.checked_add(size).and_then(up).ok_or(damaged)?;
                let fits = offset.checked_add(stored).is_some_and(|end| end <= length)
                    && stored <= size
                    && offset % PAGE == at % PAGE
                    // In order, and no two in one page.
                    && at & !(PAGE - 1) >= last;
                if !fits {
                    return Err(damaged);
                }
                if flags & 3 == 3 {
                    return Err(Wrong::WritesCode);
                }
                let prot = if flags & 1 != 0 { space::EXEC } else { 0 }
                    | if flags & 2 != 0 { space::WRITE } else { 0 }
                    | if flags & 4 != 0 { space::READ } else { 0 };
                last = end;
                image.segments.push(Segment { at, size, offset, stored, prot });
            }
            INTERP => {
                // The name and its zero.
                if !(2..=256).contains(&stored) || offset.checked_add(stored).is_none_or(|end| end > length) {
                    return Err(damaged);
                }
                image.interpreter = Some((offset, stored - 1));
            }
            PHDR => image.headers = at,
            _ => {}
        }
    }
    let Some(first) = image.segments.first() else { return Err(damaged) };
    if first.at >= PAGE && !fixed || !image.segments.iter().any(|s| s.prot & space::EXEC != 0 && (s.at..s.at + s.size).contains(&entry)) {
        return Err(damaged);
    }
    if image.headers == 0 {
        // Without a header about them they are where the file's part with
        // them is.
        let holds = |s: &&Segment| s.offset <= table && table - s.offset < s.stored;
        image.headers = image.segments.iter().find(holds).map_or(0, |s| s.at + (table - s.offset));
    }
    image.end = last;
    Ok(image)
}

/// The versions of its functions that a library has, as `GLIBC_2.38`; `file` is all of it.
pub fn versions(file: &[u8]) -> Vec<&str> {
    let named = || {
        // 64 bits, little endian, x86-64. It is not started, so it need not have a place to start at.
        if file.get(..6)? != b"\x7fELF\x02\x01" || short(file, 18)? != 62 {
            return None;
        }
        let table = usize::try_from(word(file, 32)?).ok()?;
        let count = usize::from(short(file, 56)?);
        let headers = || file.get(table..).into_iter().flat_map(|rest| rest.chunks_exact(PROGRAM_HEADER)).take(count);
        let place = |at: u64| {
            headers().filter(|header| half(header, 0) == Some(LOAD)).find_map(|header| {
                let within = at.checked_sub(word(header, 16)?).filter(|&within| Some(within) < word(header, 32))?;
                usize::try_from(word(header, 8)?.checked_add(within)?).ok()
            })
        };
        let dynamic = headers().find(|header| half(header, 0) == Some(DYNAMIC))?;
        let part = file.get(usize::try_from(word(dynamic, 8)?).ok()?..)?;
        let part = part.get(..usize::try_from(word(dynamic, 32)?).ok()?)?;
        let told = |kind: u64| part.chunks_exact(16).find(|entry| word(entry, 0) == Some(kind)).and_then(|entry| word(entry, 8));
        let (texts, mut at, count) = (place(told(5)?)?, place(told(0x6fff_fffc)?)?, told(0x6fff_fffd)?);
        let mut all = Vec::new();
        for _ in 0..count.min(4096) {
            let name = at.checked_add(half(file, at.checked_add(12)?)? as usize)?;
            let name = file.get(texts.checked_add(half(file, name)? as usize)?..)?;
            all.push(core::str::from_utf8(name.split(|&b| b == 0).next()?).ok()?);
            at = at.checked_add(half(file, at.checked_add(16)?)? as usize)?;
        }
        Some(all)
    };
    named().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::{EXEC, READ, WRITE};

    fn file(kind: u16, headers: &[[u64; 7]]) -> Vec<u8> {
        let mut out = b"\x7fELF\x02\x01\x01".to_vec();
        out.resize(16, 0);
        out.extend(kind.to_le_bytes());
        out.extend(62u16.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        for word in [0x1000u64, 64, 0] {
            out.extend(word.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        for short in [64u16, 56, headers.len() as u16, 0, 0, 0] {
            out.extend(short.to_le_bytes());
        }
        for h in headers {
            out.extend((h[0] as u32).to_le_bytes());
            out.extend((h[1] as u32).to_le_bytes());
            for word in [h[2], h[3], h[3], h[4], h[5], h[6]] {
                out.extend(word.to_le_bytes());
            }
        }
        out.resize(0x3000, 0);
        out
    }
    const GOOD: [[u64; 7]; 3] = [[1, 4, 0, 0, 0x400, 0x400, 4096], [1, 5, 0x1000, 0x1000, 0x800, 0x800, 4096], [1, 6, 0x1e00, 0x2e00, 0x100, 0x9000, 4096]];

    #[test]
    fn a_program_is_read() {
        let bytes = file(3, &GOOD);
        let image = parse(&bytes, bytes.len() as u64).unwrap();
        assert_eq!((image.entry, image.headers, image.count, image.end), (0x1000, 64, 3, 0xc000));
        assert_eq!(image.segments.iter().map(|s| s.prot).collect::<Vec<_>>(), [READ, READ | EXEC, READ | WRITE]);
        assert_eq!(image.interpreter, None);
        let mut with = GOOD.to_vec();
        with.push([3, 4, 0x200, 0x200, 28, 28, 1]);
        let bytes = file(3, &with);
        assert_eq!(parse(&bytes, bytes.len() as u64).unwrap().interpreter, Some((0x200, 27)));
    }

    #[test]
    fn what_can_not_run_is_refused_with_the_reason() {
        let bytes = file(3, &GOOD);
        let all = bytes.len() as u64;
        assert_eq!(parse(b"MZ", 2), Err(Wrong::NotElf));
        assert!(parse(&file(2, &GOOD), all).is_ok_and(|image| image.fixed));
        assert_eq!(parse(&file(1, &GOOD), all), Err(Wrong::Kind));
        let mut other = bytes.clone();
        other[18] = 183;
        assert_eq!(parse(&other, all), Err(Wrong::Processor));
        for (which, what, value, why) in [
            (1, 1, 7, Wrong::WritesCode),
            (1, 4, 0x9000, Wrong::Damaged),
            (1, 2, 0x1008, Wrong::Damaged),
            (1, 2, u64::MAX - 0xfff, Wrong::Damaged),
            (1, 3, 0, Wrong::Damaged),
            (2, 5, u64::MAX, Wrong::Damaged),
            (1, 1, 4, Wrong::Damaged),
            (2, 5, 1, Wrong::Damaged),
        ] {
            let mut headers = GOOD;
            headers[which][what] = value;
            assert_eq!(parse(&file(3, &headers), all), Err(why), "{which} {what} {value:x}");
        }
    }

    #[test]
    fn no_bytes_break_it() {
        let bytes = file(3, &GOOD);
        for cut in 0..300 {
            let _ = parse(&bytes[..cut], cut as u64);
        }
        for at in 0..64 + 56 * 3 {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut changed = bytes.clone();
                changed[at] = value;
                let _ = parse(&changed, bytes.len() as u64);
            }
        }
    }
    /// A library has no place to start at, and tells of its functions all the same.
    #[test]
    fn versions_of_a_library() {
        let mut library = file(3, &[[1, 4, 0, 0, 0x400, 0x400, 4096], [1, 6, 0x1e00, 0x2e00, 0x100, 0x9000, 4096], [2, 6, 0x1e00, 0x2e00, 64, 64, 8]]);
        library[24..32].fill(0);
        for (n, word) in [5u64, 0x300, 0x6fff_fffc, 0x200, 0x6fff_fffd, 2, 0, 0].into_iter().enumerate() {
            library[0x1e00 + n * 8..][..8].copy_from_slice(&word.to_le_bytes());
        }
        // Each names what is in the texts, and how far it is to the next.
        for (at, words) in [(0x200, [0u32, 0, 0, 20, 28]), (0x21c, [0, 0, 0, 20, 0])] {
            for (n, word) in words.into_iter().enumerate() {
                library[at + n * 4..][..4].copy_from_slice(&word.to_le_bytes());
            }
        }
        library[0x214..0x218].copy_from_slice(&1u32.to_le_bytes());
        library[0x230..0x234].copy_from_slice(&11u32.to_le_bytes());
        library[0x301..0x315].copy_from_slice(b"libm.so.6\0GLIBC_2.2\0");
        assert_eq!(parse(&library, library.len() as u64), Err(Wrong::Damaged));
        assert_eq!(versions(&library), ["libm.so.6", "GLIBC_2.2"]);
        // Cut short or changed anywhere, it is only not known.
        for end in 0..0x320 {
            versions(&library[..end]);
        }
        assert!(versions(&library[..0x1e10]).is_empty());
        library[18] = 183;
        assert!(versions(&library).is_empty());
    }
}
