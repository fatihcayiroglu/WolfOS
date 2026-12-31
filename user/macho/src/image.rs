//! A Mach-O file: which part is for this processor, what of it goes where, and
//! what it asks for.

use alloc::{string::String, vec::Vec};

use crate::{text, word32, word64};

const THIN: u32 = 0xfeed_facf;
const FAT: [u8; 4] = [0xca, 0xfe, 0xba, 0xbe];
const X86_64: u32 = 0x0100_0007;
const PROGRAM: u32 = 2;
/// A library, and what a program loads by itself later.
const LIBRARY: u32 = 6;
const BUNDLE: u32 = 8;
const MOVABLE: u32 = 0x20_0000;
const PAGE: u64 = 4096;
/// No program has more; a damaged file might say so.
const COMMANDS: u32 = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wrong {
    /// Not a Mach-O file.
    Other,
    /// For other processors only.
    Processor,
    /// A library, an object file or the like.
    Kind,
    /// It can only be where another process' program would be.
    Fixed,
    Damaged,
}

impl Wrong {
    pub fn text(self) -> &'static str {
        match self {
            Self::Other => "that is not a program for macOS",
            Self::Processor => "it is for other processors: only x86-64 programs run",
            Self::Kind => "that is not a program, but a part of one",
            Self::Fixed => "it can not be moved in memory, which it has to be here",
            Self::Damaged => "the file is damaged",
        }
    }
}

/// A part of the file in memory. Addresses are as the file has them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Segment {
    pub at: u64,
    pub size: u64,
    /// Where it is in the part of the file that is for this processor.
    pub offset: u64,
    pub stored: u64,
    /// 1 read, 2 write, 4 run.
    pub prot: u8,
}

/// The sections that need something done.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Addresses of functions to call first.
    Begin,
    /// The same as distances from the image's begin.
    BeginOffsets,
    /// What each thread has a copy of, first values and zeros.
    ThreadValues,
    ThreadZeros,
    /// A thread's variables: a function, a key and a distance each.
    ThreadNames,
    /// How to go back from each function, the short way and DWARF's.
    Unwind,
    Frames,
    /// Objective-C's lists of addresses: classes, what is added to others,
    /// protocols, and the names of messages.
    Classes,
    Categories,
    Protocols,
    Messages,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Section {
    pub kind: Kind,
    pub at: u64,
    pub size: u64,
}

/// These too are known by their names alone.
const LISTS: [(&[u8], Kind); 4] =
    [(b"__objc_classlist", Kind::Classes), (b"__objc_catlist\0", Kind::Categories), (b"__objc_protolist", Kind::Protocols), (b"__objc_selrefs\0", Kind::Messages)];

/// A part of the file, from its begin on.
pub type Part = (usize, usize);

/// Where it is said what has to be put right once it is known where all is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Fixes {
    pub rebase: Part,
    pub bind: Part,
    /// Names that the program and its libraries all have, and share the first of.
    pub shared: Part,
    pub lazy: Part,
    pub chains: Part,
    /// The program's own names: see [`crate::fix::own`].
    pub names: Part,
}

/// A library that is asked for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Library {
    pub name: String,
    pub may_miss: bool,
    /// What it has is had here too.
    pub passed_on: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Image {
    /// Where the part for this processor is in the file.
    pub offset: usize,
    pub length: usize,
    pub segments: Vec<Segment>,
    /// Where each begins as the file counts them, with one that nothing may touch.
    pub begins: Vec<u64>,
    /// The first address, and the first behind it.
    pub base: u64,
    pub end: u64,
    /// `main`; 0 in a library.
    pub entry: u64,
    /// That is not `main` but what calls it, as programs before macOS 10.8 have it.
    pub starts_itself: bool,
    pub sections: Vec<Section>,
    /// They are known by their number in this list.
    pub libraries: Vec<Library>,
    /// What a library calls itself, and where libraries are looked for.
    pub name: Option<String>,
    pub places: Vec<String>,
    pub fixes: Fixes,
    /// The macOS it was made for, as `major << 16 | minor << 8`; 0 if it does not say.
    pub made_for: u32,
}

/// The part of a file that is for x86-64 processors.
fn slice(file: &[u8]) -> Result<(usize, usize), Wrong> {
    if file.get(..4) != Some(&FAT) {
        return Ok((0, file.len()));
    }
    // These numbers have their big end first.
    let word = |at: usize| file.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes).ok_or(Wrong::Damaged);
    // Java's files begin the same, with a version here.
    let count = word(4)?;
    if count > 30 {
        return Err(Wrong::Other);
    }
    for n in 0..count as usize {
        if word(8 + n * 20)? == X86_64 {
            let (at, length) = (word(16 + n * 20)? as usize, word(20 + n * 20)? as usize);
            return if at % PAGE as usize == 0 && at.checked_add(length).is_some_and(|end| end <= file.len()) { Ok((at, length)) } else { Err(Wrong::Damaged) };
        }
    }
    Err(Wrong::Processor)
}

/// Whether a file with this begin is for macOS at all.
pub fn is_one(head: &[u8]) -> bool {
    word32(head, 0) == Some(THIN) || head.get(..4) == Some(&FAT) && head.get(4..7) == Some(&[0; 3]) && head.get(7).is_some_and(|&n| n <= 30)
}

/// A program.
pub fn parse(file: &[u8]) -> Result<Image, Wrong> {
    parse_one(file, &[PROGRAM])
}
/// A library or a bundle, which is loaded into a program.
pub fn parse_library(file: &[u8]) -> Result<Image, Wrong> {
    parse_one(file, &[LIBRARY, BUNDLE])
}
fn parse_one(file: &[u8], kinds: &[u32]) -> Result<Image, Wrong> {
    let (offset, length) = slice(file)?;
    let file = &file[offset..offset + length];
    let word = |at: usize| word32(file, at).ok_or(Wrong::Damaged);
    if word32(file, 0) != Some(THIN) {
        return Err(Wrong::Other);
    }
    if word(4)? != X86_64 {
        return Err(Wrong::Processor);
    }
    let kind = word(12)?;
    if !kinds.contains(&kind) {
        return Err(Wrong::Kind);
    }
    // Libraries always can be.
    if kind == PROGRAM && word(24)? & MOVABLE == 0 {
        return Err(Wrong::Fixed);
    }
    let count = word(16)?;
    if count > COMMANDS {
        return Err(Wrong::Damaged);
    }
    let mut image = Image { offset, length, segments: Vec::new(), begins: Vec::new(), base: 0, end: 0, entry: 0, starts_itself: false, sections: Vec::new(), libraries: Vec::new(), name: None, places: Vec::new(), fixes: Fixes::default(), made_for: 0 };
    let (mut at, mut entry) = (32, None);
    for _ in 0..count {
        let (command, size) = (word(at)?, word(at + 4)? as usize);
        let body = file.get(at..at.checked_add(size).ok_or(Wrong::Damaged)?).filter(|b| b.len() >= 8).ok_or(Wrong::Damaged)?;
        command_in(&mut image, command, body, length, &mut entry).ok_or(Wrong::Damaged)?;
        at += size;
    }
    image.segments.sort_by_key(|s| s.at);
    let (Some(first), Some(last)) = (image.segments.first(), image.segments.last()) else { return Err(Wrong::Damaged) };
    (image.base, image.end) = (first.at, last.at + last.size);
    // Its header is the first thing in memory; nothing lies over another.
    if first.offset != 0 || image.segments.windows(2).any(|two| two[0].at + two[0].size > two[1].at) {
        return Err(Wrong::Damaged);
    }
    // Where `main` is, is said as a place in the file.
    if kind == PROGRAM && image.starts_itself {
        if !image.segments.iter().any(|s| s.prot & 4 != 0 && (s.at..s.at + s.stored).contains(&image.entry)) {
            return Err(Wrong::Damaged);
        }
    } else if kind == PROGRAM {
        let entry = entry.ok_or(Wrong::Kind)?;
        let holds = image.segments.iter().find(|s| s.prot & 4 != 0 && (s.offset..s.offset + s.stored).contains(&entry)).ok_or(Wrong::Damaged)?;
        image.entry = holds.at + (entry - holds.offset);
    }
    if image.sections.iter().any(|s| !image.segments.iter().any(|g| s.at >= g.at && s.at.checked_add(s.size).is_some_and(|end| end <= g.at + g.size))) {
        return Err(Wrong::Damaged);
    }
    Ok(image)
}

fn command_in(image: &mut Image, command: u32, body: &[u8], length: usize, entry: &mut Option<u64>) -> Option<()> {
    let part = |at: usize| {
        let (offset, size) = (word32(body, at)? as usize, word32(body, at + 4)? as usize);
        (offset.checked_add(size)? <= length).then_some((offset, size))
    };
    match command {
        // A segment
        0x19 => {
            let long = |at| word64(body, at);
            let (at, size, offset, stored) = (long(24)?, long(32)?, long(40)?, long(48)?);
            let prot = word32(body, 60)?;
            at.checked_add(size).filter(|&end| end < 1 << 47)?;
            // An empty one counts too: others are named by their number.
            image.begins.push(at);
            // What nothing may touch.
            if at == 0 && stored == 0 && prot == 0 {
                return Some(());
            }
            if stored > size || offset.checked_add(stored)? > length as u64 || !at.is_multiple_of(PAGE) || !offset.is_multiple_of(PAGE) && stored != 0 {
                return None;
            }
            image.segments.push(Segment { at, size: size.checked_next_multiple_of(PAGE)?, offset, stored, prot: prot as u8 & 7 });
            for n in 0..word32(body, 64)? as usize {
                let section = 72 + n.checked_mul(80)?;
                let kind = match word32(body, section + 64)? & 0xff {
                    0x09 => Kind::Begin,
                    0x16 => Kind::BeginOffsets,
                    0x11 => Kind::ThreadValues,
                    0x12 => Kind::ThreadZeros,
                    0x13 => Kind::ThreadNames,
                    // These two are only known by their names.
                    0 if body.get(section..section + 16) == Some(b"__unwind_info\0\0\0") => Kind::Unwind,
                    _ if let Some(&(_, kind)) = LISTS.iter().find(|(name, _)| body.get(section..section + name.len()) == Some(*name)) => kind,
                    0 | 0xb if body.get(section..section + 11) == Some(b"__eh_frame\0") => Kind::Frames,
                    _ => continue,
                };
                image.sections.push(Section { kind, at: word64(body, section + 32)?, size: word64(body, section + 40)? });
            }
        }
        // Where it begins
        0x8000_0028 => *entry = Some(word64(body, 8)?),
        // The registers it begins with, of which only the place counts
        5 if word32(body, 8)? == 4 => (image.entry, image.starts_itself) = (word64(body, 144)?, true),
        // Libraries: needed; one that may be missing; passed on; needed late; one that needs this.
        0xc | 0x8000_0018 | 0x8000_001f | 0x20 | 0x8000_0023 => image.libraries.push(Library {
            name: text(body, word32(body, 8)? as usize)?.into(),
            may_miss: command == 0x8000_0018,
            passed_on: command == 0x8000_001f,
        }),
        0xd => image.name = Some(text(body, word32(body, 8)? as usize)?.into()),
        0x8000_001c => image.places.push(text(body, word32(body, 8)? as usize)?.into()),
        0x22 | 0x8000_0022 => {
            (image.fixes.rebase, image.fixes.bind, image.fixes.shared) = (part(8)?, part(16)?, part(24)?);
            (image.fixes.lazy, image.fixes.names) = (part(32)?, part(40)?);
        }
        // What it was made with: the older way, and the one that says for which system.
        0x24 => image.made_for = word32(body, 12)?,
        0x32 if word32(body, 8)? == 1 => image.made_for = word32(body, 16)?,
        0x8000_0033 => image.fixes.names = part(8)?,
        0x8000_0034 => image.fixes.chains = part(8)?,
        _ => {}
    }
    Some(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::vec;

    fn put(to: &mut Vec<u8>, words: &[u32]) {
        words.iter().for_each(|w| to.extend(w.to_le_bytes()));
    }
    fn long(to: &mut Vec<u8>, words: &[u64]) {
        words.iter().for_each(|w| to.extend(w.to_le_bytes()));
    }
    fn segment(at: u64, size: u64, offset: u64, stored: u64, prot: u32, sections: &[(u32, u64, u64)]) -> Vec<u8> {
        let mut body = Vec::new();
        put(&mut body, &[0x19, 72 + 80 * sections.len() as u32]);
        body.extend([0; 16]);
        long(&mut body, &[at, size, offset, stored]);
        put(&mut body, &[prot, prot, sections.len() as u32, 0]);
        for (kind, at, size) in sections {
            body.extend([0; 32]);
            long(&mut body, &[*at, *size]);
            put(&mut body, &[0, 0, 0, 0, *kind, 0, 0, 0]);
        }
        body
    }

    pub const BASE: u64 = 0x1_0000_0000;

    /// A page of code, one of data and one that says what to put right.
    pub fn program(info: Option<[&[u8]; 3]>, chains: &[u8], data: &[u8]) -> Vec<u8> {
        let mut commands = vec![
            segment(0, BASE, 0, 0, 0, &[]),
            segment(BASE, 4096, 0, 4096, 5, &[]),
            segment(BASE + 4096, 8192, 4096, 4096, 3, &[(0x13, BASE + 4096, 24), (0x12, BASE + 8192, 16)]),
        ];
        let mut last: Vec<u8> = Vec::new();
        if let Some(parts) = info {
            let mut body = Vec::new();
            put(&mut body, &[0x8000_0022, 48]);
            for (n, part) in [parts[0], parts[1], &[], parts[2], &[]].iter().enumerate() {
                put(&mut body, &[if n == 2 { 0 } else { 8192 + last.len() as u32 }, part.len() as u32]);
                last.extend(*part);
            }
            commands.push(body);
        } else {
            let mut body = Vec::new();
            put(&mut body, &[0x8000_0034, 16, 8192, chains.len() as u32]);
            last.extend(chains);
            commands.push(body);
        }
        commands.push(segment(BASE + 12288, 4096, 8192, last.len() as u64, 1, &[]));
        let mut main = Vec::new();
        put(&mut main, &[0x8000_0028, 24, 3000, 0, 0, 0]);
        commands.push(main);
        let mut library = Vec::new();
        put(&mut library, &[0xc, 56, 24, 0, 0, 0]);
        library.extend(b"/usr/lib/libSystem.B.dylib");
        library.resize(56, 0);
        commands.push(library);
        let mut file = Vec::new();
        put(&mut file, &[THIN, X86_64, 3, PROGRAM, commands.len() as u32, commands.iter().map(Vec::len).sum::<usize>() as u32, MOVABLE | 0x85, 0]);
        commands.iter().for_each(|c| file.extend(c));
        file.resize(4096, 0);
        file.extend(data);
        file.resize(8192, 0);
        file.extend(last);
        file
    }

    #[test]
    fn a_program_is_read() {
        let file = program(Some([b"", b"", b""]), b"", b"");
        let image = parse(&file).unwrap();
        assert_eq!((image.base, image.end, image.entry), (BASE, BASE + 16384, BASE + 3000));
        assert_eq!(image.segments.iter().map(|s| (s.at - BASE, s.size, s.stored, s.prot)).collect::<Vec<_>>(), [(0, 4096, 4096, 5), (4096, 8192, 4096, 3), (12288, 4096, 0, 1)]);
        assert_eq!(image.libraries, [Library { name: "/usr/lib/libSystem.B.dylib".into(), may_miss: false, passed_on: false }]);
        // It is no library.
        assert_eq!(parse_library(&file), Err(Wrong::Kind));
        assert_eq!(image.sections, [Section { kind: Kind::ThreadNames, at: BASE + 4096, size: 24 }, Section { kind: Kind::ThreadZeros, at: BASE + 8192, size: 16 }]);
        assert!(is_one(&file) && !is_one(b"\x7fELF") && !is_one(b""));
    }

    #[test]
    fn an_old_program_starts_itself() {
        let mut file = program(Some([b"", b"", b""]), b"", b"");
        // Its registers come after all others, and what was there is nothing now.
        let at = (32..1000).step_by(8).find(|&at| word32(&file, at) == Some(0x8000_0028)).unwrap();
        file[at..at + 4].copy_from_slice(&0x1bu32.to_le_bytes());
        let (count, size) = (word32(&file, 16).unwrap(), word32(&file, 20).unwrap());
        let end = 32 + size as usize;
        let mut old = Vec::new();
        put(&mut old, &[5, 184, 4, 42]);
        old.resize(184, 0);
        old[144..152].copy_from_slice(&(BASE + 3000).to_le_bytes());
        file[end..end + 184].copy_from_slice(&old);
        file[16..20].copy_from_slice(&(count + 1).to_le_bytes());
        file[20..24].copy_from_slice(&(size + 184).to_le_bytes());
        let image = parse(&file).unwrap();
        assert_eq!((image.entry, image.starts_itself), (BASE + 3000, true));
        // Outside of what may run.
        file[end + 144..end + 152].copy_from_slice(&(BASE + 5000).to_le_bytes());
        assert_eq!(parse(&file), Err(Wrong::Damaged));
    }

    #[test]
    fn a_library_is_read() {
        let mut file = program(Some([b"", b"", b""]), b"", b"");
        file[12..16].copy_from_slice(&LIBRARY.to_le_bytes());
        // Its place says what it is called instead of where `main` is, and its library may
        // be missing.
        let at = (32..1000).step_by(8).find(|&at| word32(&file, at) == Some(0x8000_0028)).unwrap();
        file[at..at + 24].copy_from_slice(b"\x0d\0\0\0\x18\0\0\0\x10\0\0\0\0\0\0\0@a/b\0\0\0\0");
        file[at + 24..at + 28].copy_from_slice(&0x8000_0018u32.to_le_bytes());
        let image = parse_library(&file).unwrap();
        assert_eq!(image.begins, [0, BASE, BASE + 4096, BASE + 12288]);
        assert_eq!((image.entry, image.name.as_deref(), image.libraries[0].may_miss), (0, Some("@a/b"), true));
        assert_eq!(parse(&file), Err(Wrong::Kind));
        file[at..at + 4].copy_from_slice(&0x8000_001cu32.to_le_bytes());
        assert_eq!(parse_library(&file).unwrap().places, ["@a/b"]);
    }

    #[test]
    fn the_part_for_this_processor_is_taken() {
        let thin = program(Some([b"", b"", b""]), b"", b"");
        let with = |processors: [u32; 2]| {
            let mut fat = FAT.to_vec();
            for word in [2, processors[0], 0, 4096, thin.len() as u32, 12, processors[1], 0, 16384, thin.len() as u32, 12] {
                fat.extend(word.to_be_bytes());
            }
            for at in [4096, 16384] {
                fat.resize(at, 0);
                fat.extend(&thin);
            }
            fat
        };
        assert_eq!(parse(&with([0x0100_000c, X86_64])).unwrap().offset, 16384);
        assert_eq!(parse(&with([X86_64, 0x0100_000c])).unwrap().offset, 4096);
        assert_eq!(parse(&with([0x0100_000c, 7])), Err(Wrong::Processor));
        assert!(is_one(&with([7, 7])));
        // A class of Java's
        assert_eq!(parse(b"\xca\xfe\xba\xbe\0\0\0\x41"), Err(Wrong::Other));
    }

    #[test]
    fn what_can_not_run_is_refused() {
        let file = program(Some([b"", b"", b""]), b"", b"");
        let with = |at: usize, value: u32| {
            let mut file = file.clone();
            file[at..at + 4].copy_from_slice(&value.to_le_bytes());
            parse(&file)
        };
        assert_eq!(with(0, 0x464c_457f), Err(Wrong::Other));
        assert_eq!(with(4, 0x0100_000c), Err(Wrong::Processor));
        assert_eq!(with(12, 6), Err(Wrong::Kind));
        assert_eq!(with(24, 0x85), Err(Wrong::Fixed));
        assert_eq!(with(16, u32::MAX), Err(Wrong::Damaged));
        assert_eq!(parse(b""), Err(Wrong::Other));
        // Cut off or changed anywhere it is refused, or read, and nothing else.
        for length in 0..file.len().min(1200) {
            let _ = parse(&file[..length]);
        }
        for at in 0..1000 {
            for value in [0, 1, 0x7f, 0xff] {
                let mut file = file.clone();
                file[at] = value;
                let _ = parse(&file);
            }
        }
    }
}
