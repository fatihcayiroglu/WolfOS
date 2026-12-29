//! Windows images for x86-64, PE32+ (ADR-0515): what a file says, checked, and
//! what has to be done to run it at an address of our choosing.
//!
//! Nothing in the file is believed: every offset, count and address is checked
//! against the file or the image before it is used, and a file that breaks the
//! format is refused with a reason.

use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotWindows,
    /// Made for this machine type, not x86-64.
    Machine(u16),
    Damaged(&'static str),
    /// Not movable, and its address is not ours to give.
    Fixed,
    /// A section may be written and run: no memory is both here.
    WritableCode,
    /// .NET programs are not x86-64 code.
    Managed,
}

pub const PAGE: usize = 4096;
/// The largest image taken: what a program may have in memory at all.
pub const MOST: usize = 24 << 20;

pub const EXPORT: usize = 0;
pub const IMPORT: usize = 1;
pub const RESOURCE: usize = 2;
pub const EXCEPTION: usize = 3;
pub const RELOCATION: usize = 5;
pub const TLS: usize = 9;
pub const DELAYED: usize = 13;
const MANAGED: usize = 14;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Section {
    /// Where it is in the image, and how much of the image it takes.
    pub at: usize,
    pub size: usize,
    /// Where its bytes are in the file, and how many.
    file: usize,
    filled: usize,
    pub write: bool,
    pub run: bool,
}

/// What a page of the image is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Read,
    Write,
    Run,
}

#[derive(Clone, Debug)]
pub struct Image {
    pub library: bool,
    pub entry: usize,
    /// The address its own pointers are written for.
    pub base: u64,
    pub size: usize,
    headers: usize,
    movable: bool,
    /// It says that it may be anywhere, table or not: it has nothing to change.
    anywhere: bool,
    /// 2 has windows, 3 a console.
    pub subsystem: u16,
    pub stack: u64,
    sections: Vec<Section>,
    directories: [(usize, usize); 16],
}

impl Image {
    pub fn parse(file: &[u8]) -> Result<Self, Error> {
        if file.get(..2) != Some(b"MZ") {
            return Err(Error::NotWindows);
        }
        let short = Error::Damaged("its headers are cut off");
        let header = u32_at(file, 0x3c).ok_or(short)? as usize;
        if file.get(header..).and_then(|h| h.get(..4)) != Some(b"PE\0\0") {
            return Err(Error::NotWindows);
        }
        let machine = u16_at(file, header + 4).ok_or(short)?;
        if machine != 0x8664 {
            return Err(Error::Machine(machine));
        }
        let count = usize::from(u16_at(file, header + 6).ok_or(short)?);
        let optional_bytes = usize::from(u16_at(file, header + 20).ok_or(short)?);
        let flags = u16_at(file, header + 22).ok_or(short)?;
        let o = file.get(header + 24..).and_then(|h| h.get(..optional_bytes)).ok_or(short)?;
        if u16_at(o, 0) != Some(0x20b) || o.len() < 112 {
            return Err(Error::Damaged("it is not PE32+"));
        }
        let word = |at| u32_at(o, at).unwrap_or(0) as usize;
        let (entry, section_step, file_step) = (word(16), word(32), word(36));
        let (size, headers) = (word(56), word(60));
        if section_step < PAGE || !section_step.is_power_of_two() || !file_step.is_power_of_two() || !(512..=65536).contains(&file_step) {
            return Err(Error::Damaged("its sections are not laid out in pages"));
        }
        if size == 0 || size > MOST || headers > size || headers > file.len() || entry >= size {
            return Err(Error::Damaged("its size makes no sense"));
        }
        let mut directories = [(0, 0); 16];
        for (n, directory) in directories.iter_mut().enumerate().take(word(108).min(16)) {
            let (at, length) = (u32_at(o, 112 + n * 8).ok_or(short)? as usize, u32_at(o, 116 + n * 8).ok_or(short)? as usize);
            // The fourth is an offset in the file, of signatures.
            if n != 4 && length != 0 && at != 0 {
                if at.checked_add(length).is_none_or(|end| end > size) {
                    return Err(Error::Damaged("a table is outside the image"));
                }
                *directory = (at, length);
            }
        }
        if directories[MANAGED].1 != 0 {
            return Err(Error::Managed);
        }
        let mut sections = Vec::new();
        let table = header + 24 + optional_bytes;
        let mut end = headers.next_multiple_of(PAGE);
        for n in 0..count {
            let s = file.get(table + n * 40..).and_then(|s| s.get(..40)).ok_or(short)?;
            let field = |at| u32_at(s, at).unwrap_or(0) as usize;
            let (asked, at, filled, from, what) = (field(8), field(12), field(16), field(20), field(36));
            let length = if asked == 0 { filled } else { asked };
            if at % section_step != 0 || at < end || at.checked_add(length).is_none_or(|end| end > size) {
                return Err(Error::Damaged("its sections overlap or leave the image"));
            }
            let filled = filled.min(length);
            if filled != 0 && from.checked_add(filled).is_none_or(|end| end > file.len()) {
                return Err(Error::Damaged("a section's bytes are not in the file"));
            }
            let (write, run) = (what & 0x8000_0000 != 0, what & 0x2000_0020 != 0);
            if write && run {
                return Err(Error::WritableCode);
            }
            end = at + length.next_multiple_of(PAGE);
            sections.push(Section { at, size: length, file: from, filled, write, run });
        }
        Ok(Self {
            library: flags & 0x2000 != 0,
            entry,
            base: u64_at(o, 24).unwrap_or(0),
            size: size.next_multiple_of(PAGE),
            headers,
            // The linker may have left the table away, or said that it did.
            movable: flags & 1 == 0,
            anywhere: u16_at(o, 70).unwrap_or(0) & 0x40 != 0,
            subsystem: u16_at(o, 68).unwrap_or(0),
            stack: u64_at(o, 72).unwrap_or(0),
            sections,
            directories,
        })
    }

    /// Lay the file out in `memory`, `size` zeroed bytes, as it is to be at
    /// `base`.
    pub fn place(&self, file: &[u8], memory: &mut [u8], base: u64) -> Result<(), Error> {
        let wrong = Error::Damaged("a section's bytes are not in the file");
        if memory.len() != self.size {
            return Err(Error::Damaged("its size makes no sense"));
        }
        memory[..self.headers].copy_from_slice(file.get(..self.headers).ok_or(wrong)?);
        for s in &self.sections {
            memory[s.at..s.at + s.filled].copy_from_slice(file.get(s.file..s.file + s.filled).ok_or(wrong)?);
        }
        self.relocate(memory, base.wrapping_sub(self.base))
    }

    fn relocate(&self, memory: &mut [u8], by: u64) -> Result<(), Error> {
        if by == 0 {
            return Ok(());
        }
        let (mut at, length) = self.directories[RELOCATION];
        if !self.movable || length == 0 {
            return if self.movable && self.anywhere { Ok(()) } else { Err(Error::Fixed) };
        }
        let end = at + length;
        let wrong = Error::Damaged("its relocations");
        while at + 8 <= end {
            let page = u32_at(memory, at).ok_or(wrong)? as usize;
            let block = u32_at(memory, at + 4).ok_or(wrong)? as usize;
            if block == 0 && page == 0 {
                break;
            }
            if block < 8 || block % 2 != 0 || at + block > end {
                return Err(wrong);
            }
            for slot in (at + 8..at + block).step_by(2) {
                let entry = u16_at(memory, slot).ok_or(wrong)?;
                let target = page + usize::from(entry & 0xfff);
                match entry >> 12 {
                    0 => {}
                    10 => {
                        // Neither the table itself nor what lies outside.
                        if target < end && target + 8 > self.directories[RELOCATION].0 {
                            return Err(wrong);
                        }
                        let value = u64_at(memory, target).ok_or(wrong)?.wrapping_add(by);
                        memory[target..target + 8].copy_from_slice(&value.to_le_bytes());
                    }
                    _ => return Err(wrong),
                }
            }
            at += block;
        }
        Ok(())
    }

    /// What each page of the image is for once it is ready.
    pub fn page(&self, n: usize) -> Page {
        let (from, to) = (n * PAGE, (n + 1) * PAGE);
        self.sections.iter().find(|s| s.at < to && s.at + s.size > from).map_or(Page::Read, |s| match (s.write, s.run) {
            (true, _) => Page::Write,
            (_, true) => Page::Run,
            _ => Page::Read,
        })
    }

    pub fn directory(&self, n: usize) -> Option<(usize, usize)> {
        self.directories.get(n).copied().filter(|&(_, length)| length != 0)
    }
}

/// A NUL-terminated name inside an image.
pub fn text(memory: &[u8], at: usize) -> Option<&str> {
    let rest = memory.get(at..)?;
    let length = rest.iter().take(512).position(|&b| b == 0)?;
    core::str::from_utf8(&rest[..length]).ok()
}

/// What a program wants from a library.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wanted<'a> {
    Name(&'a str),
    Number(u16),
}

/// One slot to fill: where, from which library, what.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Import<'a> {
    pub library: &'a str,
    pub what: Wanted<'a>,
    /// Where in the image its address goes.
    pub slot: usize,
    /// To be bound when it is first called. Until then its slot leads to the
    /// program's own code for that, which also says what is not there.
    pub late: bool,
}

/// Every import of an image laid out in `memory`, those to be bound late too.
pub fn each_import<'a>(image: &Image, memory: &'a [u8], mut each: impl FnMut(Import<'a>) -> Result<(), Error>) -> Result<(), Error> {
    let wrong = Error::Damaged("its imports");
    let mut table = |library: usize, names: usize, slots: usize, late: bool| -> Result<(), Error> {
        let library = text(memory, library).ok_or(wrong)?;
        let names = if names == 0 { slots } else { names };
        for n in 0.. {
            let entry = u64_at(memory, names + n * 8).ok_or(wrong)?;
            if entry == 0 {
                break;
            }
            let what = if entry >> 63 != 0 {
                Wanted::Number(entry as u16)
            } else {
                Wanted::Name(text(memory, usize::try_from(entry).map_err(|_| wrong)?.checked_add(2).ok_or(wrong)?).ok_or(wrong)?)
            };
            let slot = slots + n * 8;
            if slot + 8 > memory.len() {
                return Err(wrong);
            }
            each(Import { library, what, slot, late })?;
        }
        Ok(())
    };
    if let Some((at, length)) = image.directory(IMPORT) {
        for from in (at..at + length).step_by(20) {
            let field = |n: usize| u32_at(memory, from + n * 4).map(|v| v as usize).ok_or(wrong);
            let (names, library, slots) = (field(0)?, field(3)?, field(4)?);
            if library == 0 || slots == 0 {
                break;
            }
            table(library, names, slots, false)?;
        }
    }
    if let Some((at, length)) = image.directory(DELAYED) {
        for from in (at..at + length).step_by(32) {
            let field = |n: usize| u32_at(memory, from + n * 4).map(|v| v as usize).ok_or(wrong);
            let (what, library, slots, names) = (field(0)?, field(1)?, field(3)?, field(4)?);
            if library == 0 {
                break;
            }
            if what & 1 == 0 {
                return Err(wrong);
            }
            table(library, names, slots, true)?;
        }
    }
    Ok(())
}

/// What a library has under a name or number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Export<'a> {
    At(usize),
    /// It is another library's: `LIBRARY.NAME` or `LIBRARY.#NUMBER`.
    Elsewhere(&'a str),
}

pub fn export<'a>(image: &Image, memory: &'a [u8], wanted: Wanted<'_>) -> Option<Export<'a>> {
    let (at, length) = image.directory(EXPORT)?;
    let field = |n: usize| u32_at(memory, at + n * 4).map(|v| v as usize);
    let (first, functions, names) = (field(4)?, field(5)?, field(6)?);
    let (function_table, name_table, number_table) = (field(7)?, field(8)?, field(9)?);
    let index = match wanted {
        Wanted::Number(number) => usize::from(number).checked_sub(first)?,
        Wanted::Name(name) => {
            // The names are sorted.
            let (mut low, mut high) = (0, names);
            loop {
                if low >= high {
                    return None;
                }
                let middle = (low + high) / 2;
                let here = text(memory, u32_at(memory, name_table.checked_add(middle * 4)?)? as usize)?;
                match here.cmp(name) {
                    core::cmp::Ordering::Equal => break usize::from(u16_at(memory, number_table.checked_add(middle * 2)?)?),
                    core::cmp::Ordering::Less => low = middle + 1,
                    core::cmp::Ordering::Greater => high = middle,
                }
            }
        }
    };
    if index >= functions {
        return None;
    }
    let to = u32_at(memory, function_table.checked_add(index * 4)?)? as usize;
    match to {
        0 => None,
        _ if (at..at + length).contains(&to) => Some(Export::Elsewhere(text(memory, to)?)),
        _ if to < memory.len() => Some(Export::At(to)),
        _ => None,
    }
}

/// Thread-local storage: the bytes a thread starts with, how many zeros follow
/// them, where the slot's number goes and the functions to be told of threads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tls {
    pub from: usize,
    pub filled: usize,
    pub zeros: usize,
    pub index: usize,
    /// Where the list of functions is; 0 for none. Each is an address.
    pub told: usize,
}

/// The addresses in it are of the image at `base`.
pub fn tls(image: &Image, memory: &[u8], base: u64) -> Result<Option<Tls>, Error> {
    let Some((at, _)) = image.directory(TLS) else { return Ok(None) };
    let wrong = Error::Damaged("its thread-local storage");
    let inside = |address: u64| usize::try_from(address.wrapping_sub(base)).ok().filter(|&at| at < memory.len()).ok_or(wrong);
    let word = |n: usize| u64_at(memory, at + n * 8).ok_or(wrong);
    let (start, end) = (word(0)?, word(1)?);
    let filled = usize::try_from(end.checked_sub(start).ok_or(wrong)?).map_err(|_| wrong)?;
    let from = if filled == 0 { 0 } else { inside(start)? };
    if from + filled > memory.len() {
        return Err(wrong);
    }
    let zeros = u32_at(memory, at + 32).ok_or(wrong)? as usize;
    if filled + zeros > MOST {
        return Err(wrong);
    }
    let index = inside(word(2)?)?;
    let told = if word(3)? == 0 { 0 } else { inside(word(3)?)? };
    Ok(Some(Tls { from, filled, zeros, index, told }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const BASE: u64 = 0x1_4000_0000;

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }
    fn put32(bytes: &mut [u8], at: usize, value: u32) {
        put(bytes, at, &value.to_le_bytes());
    }
    fn put64(bytes: &mut [u8], at: usize, value: u64) {
        put(bytes, at, &value.to_le_bytes());
    }

    const PE: usize = 0x80;
    const OPTIONAL: usize = PE + 24;
    const SECTIONS: usize = OPTIONAL + 240;

    fn directory(file: &mut [u8], n: usize, at: u32, length: u32) {
        put32(file, OPTIONAL + 112 + n * 8, at);
        put32(file, OPTIONAL + 116 + n * 8, length);
    }

    /// Code at 0x1000, what is only read at 0x2000 and data at 0x3000, each
    /// from its own 512 bytes of the file.
    fn file() -> Vec<u8> {
        let mut f = vec![0; 0x200 * 4];
        put(&mut f, 0, b"MZ");
        put32(&mut f, 0x3c, PE as u32);
        put(&mut f, PE, b"PE\0\0\x64\x86\x03\0");
        put(&mut f, PE + 20, &[240, 0, 0x22, 0]);
        put(&mut f, OPTIONAL, &[0x0b, 2]);
        for (at, value) in [(16, 0x1010), (32, 0x1000), (36, 0x200), (56, 0x4000), (60, 0x200), (108, 16)] {
            put32(&mut f, OPTIONAL + at, value);
        }
        put64(&mut f, OPTIONAL + 24, BASE);
        put(&mut f, OPTIONAL + 68, &[3, 0]);
        put64(&mut f, OPTIONAL + 72, 1 << 20);
        for (n, (size, what)) in [(0x100, 0x6000_0020), (0x800, 0x4000_0040), (0x900, 0xc000_0040)].into_iter().enumerate() {
            let s = SECTIONS + n * 40;
            for (at, value) in [(8, size), (12, 0x1000 * (n as u32 + 1)), (16, 0x200), (20, 0x200 * (n as u32 + 1)), (36, what)] {
                put32(&mut f, s + at, value);
            }
        }
        f[0x200..0x400].fill(0xcc);
        // At 0x3010 a pointer to 0x1010, and that it is one.
        put64(&mut f, 0x610, BASE + 0x1010);
        put32(&mut f, 0x400, 0x3000);
        put32(&mut f, 0x404, 12);
        put(&mut f, 0x408, &[0x10, 0xa0, 0, 0]);
        directory(&mut f, RELOCATION, 0x2000, 12);
        f
    }

    /// Two imports of `a.dll`, by name and number.
    fn with_imports(f: &mut Vec<u8>) {
        directory(f, IMPORT, 0x2040, 40);
        for (at, value) in [(0, 0x2080), (12, 0x20c0), (16, 0x3080)] {
            put32(f, 0x440 + at, value);
        }
        put64(f, 0x480, 0x20a0);
        put64(f, 0x488, 1 << 63 | 17);
        put(f, 0x4a2, b"Open\0");
        put(f, 0x4c0, b"a.dll\0");
    }

    /// `Alpha` at 0x1010, `Beta` in another library; numbers from 5.
    fn with_exports(f: &mut Vec<u8>) {
        directory(f, EXPORT, 0x2100, 0x80);
        for (n, value) in [(4, 5), (5, 2), (6, 2), (7, 0x2128), (8, 0x2130), (9, 0x2138)] {
            put32(f, 0x500 + n * 4, value);
        }
        for (at, value) in [(0x528, 0x1010), (0x52c, 0x2150), (0x530, 0x2140), (0x534, 0x2146)] {
            put32(f, at, value);
        }
        put(f, 0x538, &[0, 0, 1, 0]);
        put(f, 0x540, b"Alpha\0Beta\0");
        put(f, 0x550, b"b.Other\0");
    }

    fn placed(f: &[u8], base: u64) -> (Image, Vec<u8>) {
        let image = Image::parse(f).unwrap();
        let mut memory = vec![0; image.size];
        image.place(f, &mut memory, base).unwrap();
        (image, memory)
    }

    #[test]
    fn a_program_is_laid_out_and_moved() {
        let f = file();
        let (image, memory) = placed(&f, 0x80_0100_0000);
        assert_eq!((image.entry, image.size, image.subsystem, image.library), (0x1010, 0x4000, 3, false));
        assert_eq!(memory[0x1000..0x1100], [0xcc; 0x100]);
        // More of the file's bytes than the section has are not its.
        assert_eq!(memory[0x1100..0x2000], [0; 0xf00]);
        assert_eq!(u64_at(&memory, 0x3010), Some(0x80_0100_1010));
        assert_eq!([0, 1, 2, 3].map(|n| image.page(n)), [Page::Read, Page::Run, Page::Read, Page::Write]);
        assert_eq!(u64_at(&placed(&f, BASE).1, 0x3010), Some(BASE + 0x1010));
    }

    #[test]
    fn what_can_not_run_is_refused_with_the_reason() {
        let refused = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut f = file();
            change(&mut f);
            Image::parse(&f).err()
        };
        assert_eq!(refused(&|_| {}), None);
        assert_eq!(refused(&|f| f[0] = b'X'), Some(Error::NotWindows));
        assert_eq!(refused(&|f| f.truncate(40)), Some(Error::Damaged("its headers are cut off")));
        assert_eq!(refused(&|f| put(f, PE + 4, &[0x4c, 1])), Some(Error::Machine(0x14c)));
        assert_eq!(refused(&|f| put32(f, SECTIONS + 36, 0xe000_0020)), Some(Error::WritableCode));
        assert_eq!(refused(&|f| directory(f, 14, 0x2000, 8)), Some(Error::Managed));
        for (at, value) in [
            (OPTIONAL + 56, u32::MAX),
            (OPTIONAL + 56, 0x3000),
            (OPTIONAL + 16, 0x4000),
            (OPTIONAL + 32, 0x200),
            (OPTIONAL + 60, 0x10000),
            (SECTIONS + 12, 0x1008),
            (SECTIONS + 40 + 12, 0x1000),
            (SECTIONS + 80 + 8, 0x1001),
            (SECTIONS + 20, 0xffff_ff00),
            (OPTIONAL + 112 + 8, 0x3ffc),
        ] {
            let damaged = refused(&|f| {
                put32(f, OPTIONAL + 116 + 8, 40);
                put32(f, at, value);
            });
            assert!(matches!(damaged, Some(Error::Damaged(_))), "{at:#x} {value:#x}: {damaged:?}");
        }
    }

    #[test]
    fn a_file_with_any_byte_changed_never_reaches_outside() {
        let mut f = file();
        with_imports(&mut f);
        with_exports(&mut f);
        for at in 0..f.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut f = f.clone();
                f[at] = value;
                let Ok(image) = Image::parse(&f) else { continue };
                let mut memory = vec![0; image.size];
                if image.place(&f, &mut memory, 0x80_0100_0000).is_err() {
                    continue;
                }
                let _ = each_import(&image, &memory, |_| Ok(()));
                let _ = (export(&image, &memory, Wanted::Name("Beta")), export(&image, &memory, Wanted::Number(6)));
                let _ = tls(&image, &memory, 0x80_0100_0000);
            }
        }
    }

    #[test]
    fn a_program_that_can_not_be_moved_is_refused() {
        for change in [|f: &mut Vec<u8>| directory(f, RELOCATION, 0, 0), |f: &mut Vec<u8>| f[PE + 22] |= 1] {
            let mut f = file();
            change(&mut f);
            let image = Image::parse(&f).unwrap();
            assert_eq!(image.place(&f, &mut vec![0; image.size], 0x1000_0000), Err(Error::Fixed));
            assert_eq!(image.place(&f, &mut vec![0; image.size], BASE), Ok(()));
        }
        // One with nothing in it to change may be anywhere, if it says so.
        for (stripped, want) in [(0, Ok(())), (1, Err(Error::Fixed))] {
            let mut f = file();
            directory(&mut f, RELOCATION, 0, 0);
            f[PE + 22] |= stripped;
            f[PE + 24 + 70] |= 0x40;
            let image = Image::parse(&f).unwrap();
            assert_eq!(image.place(&f, &mut vec![0; image.size], 0x1000_0000), want);
        }
    }

    #[test]
    fn imports_and_exports_are_found() {
        let mut f = file();
        with_imports(&mut f);
        with_exports(&mut f);
        let (image, memory) = placed(&f, BASE);
        let mut found = Vec::new();
        each_import(&image, &memory, |import| Ok(found.push(import))).unwrap();
        assert_eq!(found, [
            Import { library: "a.dll", what: Wanted::Name("Open"), slot: 0x3080, late: false },
            Import { library: "a.dll", what: Wanted::Number(17), slot: 0x3088, late: false },
        ]);
        let get = |wanted| export(&image, &memory, wanted);
        assert_eq!(get(Wanted::Name("Alpha")), Some(Export::At(0x1010)));
        assert_eq!(get(Wanted::Number(5)), Some(Export::At(0x1010)));
        assert_eq!(get(Wanted::Name("Beta")), Some(Export::Elsewhere("b.Other")));
        for none in [Wanted::Name("Gamma"), Wanted::Name(""), Wanted::Number(4), Wanted::Number(7)] {
            assert_eq!(get(none), None);
        }
    }

    #[test]
    fn thread_local_storage_is_told() {
        let mut f = file();
        directory(&mut f, TLS, 0x2100, 40);
        for (n, value) in [0x3020, 0x3030, 0x3000, 0].into_iter().enumerate() {
            put64(&mut f, 0x500 + n * 8, if value == 0 { 0 } else { BASE + value });
        }
        put32(&mut f, 0x520, 8);
        let (image, memory) = placed(&f, BASE);
        assert_eq!(tls(&image, &memory, BASE), Ok(Some(Tls { from: 0x3020, filled: 16, zeros: 8, index: 0x3000, told: 0 })));
        assert!(tls(&image, &memory, BASE + 0x1000_0000).is_err());
    }
}
