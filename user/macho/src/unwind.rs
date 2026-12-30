//! The way back from a function to who called it, as a program for macOS says
//! it: in a short form for most functions, and in DWARF's words for the others.
//! And what a function has to do when something is thrown through it.
//!
//! The registers have the numbers DWARF gives them: 0 is `rax`, 6 `rbp`, 7 `rsp`,
//! 16 where it goes on.

use alloc::vec::Vec;

/// The program's memory; None where there is none.
pub trait Memory {
    fn bytes<const N: usize>(&self, at: u64) -> Option<[u8; N]>;
}
fn word<M: Memory>(memory: &M, at: u64) -> Option<u64> {
    memory.bytes(at).map(u64::from_le_bytes)
}
fn half<M: Memory>(memory: &M, at: u64) -> Option<u32> {
    memory.bytes(at).map(u32::from_le_bytes)
}
fn short<M: Memory>(memory: &M, at: u64) -> Option<u16> {
    memory.bytes(at).map(u16::from_le_bytes)
}

pub const RBX: usize = 3;
pub const RBP: usize = 6;
pub const RSP: usize = 7;
pub const RIP: usize = 16;
pub type Registers = [u64; 17];

/// Where a program has these tables: addresses and how many bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tables {
    pub base: u64,
    pub short: (u64, u64),
    pub dwarf: (u64, u64),
    /// Linux' list of what is in the second, sorted, and how many there are.
    pub sorted: (u64, u64),
}

/// What is known about a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Function {
    pub start: u64,
    /// Whom to ask when something is thrown through it, and what that reads.
    pub personality: u64,
    pub language: u64,
    how: How,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum How {
    Short(u32),
    /// The place of its description.
    Dwarf(u64),
}

/// The last of `count` that begins at or before `what`.
fn last(count: u64, what: u64, begin: impl Fn(u64) -> Option<u64>) -> Option<u64> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        if begin(middle)? <= what { low = middle + 1 } else { high = middle }
    }
    low.checked_sub(1)
}

/// The function with this address in it, if anything is known about it.
pub fn find<M: Memory>(memory: &M, tables: &Tables, at: u64) -> Option<Function> {
    let (list, count) = tables.sorted;
    if count != 0 {
        // Two distances each from the list's head: a function, and its description.
        let one = |n: u64, part: u64| Some(list.wrapping_add_signed((half(memory, list + 12 + n * 8 + part * 4)? as i32).into()));
        let n = last(count, at, |n| one(n, 0))?;
        return described(memory, tables, one(n, 1)?).filter(|known| at < known.end).map(|known| known.function);
    }
    if tables.short.1 >= 28 {
        let found = find_short(memory, tables, at)?;
        return match found.how {
            // The rest is an address in the other table, or 0 for one to look for.
            How::Short(code) if code >> 24 & 15 == 4 => match code & 0xff_ffff {
                0 => search(memory, tables, at),
                by => described(memory, tables, tables.dwarf.0 + u64::from(by)).map(|d| d.function),
            },
            How::Short(code) if code & 0xfff_ffff == 0 => search(memory, tables, at),
            _ => Some(found),
        };
    }
    search(memory, tables, at)
}

fn find_short<M: Memory>(memory: &M, tables: &Tables, at: u64) -> Option<Function> {
    let (own, by) = (tables.short.0, at.checked_sub(tables.base)?);
    let head = |n: u64| half(memory, own + n * 4).map(u64::from);
    if head(0)? != 1 {
        return None;
    }
    let (common, common_count, people, index, count) = (own + head(1)?, head(2)?, own + head(3)?, own + head(5)?, head(6)?);
    let entry = |n: u64, part: u64| half(memory, index + n * 12 + part * 4).map(u64::from);
    let n = last(count, by, |n| entry(n, 0))?;
    // The last one only says where all ends.
    if n + 1 >= count {
        return None;
    }
    let page = own + entry(n, 1)?;
    let (entries, many) = (page + u64::from(short(memory, page + 4)?), u64::from(short(memory, page + 6)?));
    let (start, code) = match half(memory, page)? {
        2 => {
            let one = last(many, by, |n| half(memory, entries + n * 8).map(u64::from))?;
            (half(memory, entries + one * 8)?.into(), half(memory, entries + one * 8 + 4)?)
        }
        3 => {
            let (first, codes) = (entry(n, 0)?, page + u64::from(short(memory, page + 8)?));
            let one = |n: u64| half(memory, entries + n * 4);
            let found = one(last(many, by.checked_sub(first)?, |n| one(n).map(|e| (e & 0xff_ffff).into()))?)?;
            let which = u64::from(found >> 24);
            let code = match which.checked_sub(common_count) {
                None => half(memory, common + which * 4)?,
                Some(own) => half(memory, codes + own * 4)?,
            };
            (first + u64::from(found & 0xff_ffff), code)
        }
        _ => return None,
    };
    let personality = match u64::from(code >> 28 & 3) {
        0 => 0,
        n => word(memory, tables.base + u64::from(half(memory, people + (n - 1) * 4)?))?,
    };
    let mut language = 0;
    if code & 0x4000_0000 != 0 {
        let (from, to) = (own + entry(n, 2)?, own + entry(n + 1, 2)?);
        let one = last(to.checked_sub(from)? / 8, start, |n| half(memory, from + n * 8).map(u64::from))?;
        if u64::from(half(memory, from + one * 8)?) == start {
            language = tables.base + u64::from(half(memory, from + one * 8 + 4)?);
        }
    }
    Some(Function { start: tables.base + start, personality, language, how: How::Short(code) })
}

/// Reads one thing after the other.
struct Reader<'a, M> {
    memory: &'a M,
    at: u64,
}
impl<M: Memory> Reader<'_, M> {
    fn byte(&mut self) -> Option<u8> {
        let [byte] = self.memory.bytes(self.at)?;
        self.at += 1;
        Some(byte)
    }
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let bytes = self.memory.bytes(self.at)?;
        self.at += N as u64;
        Some(bytes)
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
    /// A number as `form` says: how large, from where on, and whether what is
    /// meant is only at that address. 0 stays 0.
    fn pointer(&mut self, form: u8) -> Option<u64> {
        if form == OMIT {
            return Some(0);
        }
        let from = self.at;
        let value = match form & 15 {
            0 | 4 | 12 => u64::from_le_bytes(self.take()?),
            1 => self.number()?,
            2 => u16::from_le_bytes(self.take()?).into(),
            3 => u32::from_le_bytes(self.take()?).into(),
            9 => self.signed()? as u64,
            10 => i64::from(i16::from_le_bytes(self.take()?)) as u64,
            11 => i64::from(i32::from_le_bytes(self.take()?)) as u64,
            _ => return None,
        };
        let value = match form & 0x70 {
            _ if value == 0 => return Some(0),
            0 => value,
            0x10 => value.wrapping_add(from),
            _ => return None,
        };
        if form & 0x80 != 0 { word(self.memory, value) } else { Some(value) }
    }
}
const OMIT: u8 = 0xff;

/// A function's description in DWARF.
struct Described {
    function: Function,
    end: u64,
    /// The words all with the same begin have, and its own: from, to.
    common: (u64, u64),
    own: (u64, u64),
    by_code: u64,
    by_data: i64,
    back: u64,
}

/// One entry: where it ends, and where what follows its length begins.
fn entry<M: Memory>(memory: &M, at: u64) -> Option<(u64, u64)> {
    match half(memory, at)? {
        // A longer one than any program has.
        u32::MAX => None,
        length => Some((at + 4 + u64::from(length), at + 4)),
    }
}

fn described<M: Memory>(memory: &M, tables: &Tables, at: u64) -> Option<Described> {
    let inside = |at: u64| (at >= tables.dwarf.0 && at < tables.dwarf.0 + tables.dwarf.1).then_some(at);
    let (end, id) = entry(memory, inside(at)?)?;
    // How far before this its common part is; 0 is one of those itself.
    let by = half(memory, id).filter(|&by| by != 0)?;
    let (common_end, common) = entry(memory, inside(id.checked_sub(by.into())?)?)?;
    let mut read = Reader { memory, at: common + 4 };
    if !matches!(read.byte()?, 1 | 3) {
        return None;
    }
    let mut kinds = Vec::new();
    loop {
        match read.byte()? {
            0 => break,
            _ if kinds.len() == 8 => return None,
            kind => kinds.push(kind),
        }
    }
    let (by_code, by_data, back) = (read.number()?, read.signed()?, read.number()?);
    let (mut form, mut language_form, mut personality) = (0, OMIT, 0);
    let mut words = read.at;
    if kinds.first() == Some(&b'z') {
        let length = read.number()?;
        words = read.at + length;
        for kind in &kinds[1..] {
            match kind {
                b'L' => language_form = read.byte()?,
                b'R' => form = read.byte()?,
                b'P' => {
                    let form = read.byte()?;
                    personality = read.pointer(form)?;
                }
                b'S' | b'B' => {}
                _ => break,
            }
        }
    } else if !kinds.is_empty() {
        return None;
    }
    let mut own = Reader { memory, at: id + 4 };
    let start = own.pointer(form)?;
    let length = own.pointer(form & 15)?;
    let mut language = 0;
    let mut own_words = own.at;
    if kinds.first() == Some(&b'z') {
        let length = own.number()?;
        own_words = own.at + length;
        language = own.pointer(language_form)?;
    }
    let function = Function { start, personality, language, how: How::Dwarf(at) };
    Some(Described { function, end: start.checked_add(length)?, common: (words, common_end), own: (own_words, end), by_code, by_data, back })
}

/// Look through all of them, for one the short table does not lead to.
fn search<M: Memory>(memory: &M, tables: &Tables, at: u64) -> Option<Function> {
    let (mut place, end) = (tables.dwarf.0, tables.dwarf.0 + tables.dwarf.1);
    while place + 8 <= end {
        let (next, id) = entry(memory, place)?;
        if next == id {
            return None;
        }
        if half(memory, id)? != 0
            && let Some(known) = described(memory, tables, place)
            && (known.function.start..known.end).contains(&at)
        {
            return Some(known.function);
        }
        place = next;
    }
    None
}

/// The registers of who called `function`, which goes on at `r[RIP]`; and the
/// stack as it was before the call.
pub fn step<M: Memory>(memory: &M, tables: &Tables, function: &Function, r: &Registers) -> Option<Registers> {
    match function.how {
        How::Short(code) => step_short(memory, code, function.start, r),
        How::Dwarf(at) => step_dwarf(memory, &described(memory, tables, at)?, r),
    }
}

/// The numbers the short form has for registers: from 1 on.
const SAVED: [usize; 7] = [0, RBX, 12, 13, 14, 15, RBP];

fn step_short<M: Memory>(memory: &M, code: u32, start: u64, r: &Registers) -> Option<Registers> {
    let mut out = *r;
    let part = |shift: u32, mask: u32| u64::from(code >> shift & mask);
    match code >> 24 & 15 {
        // It has `rbp` at the end of its frame, and up to five others below.
        1 => {
            let frame = r[RBP];
            let from = frame.wrapping_sub(part(16, 0xff) * 8);
            for n in 0..5 {
                let which = part(n * 3, 7) as usize;
                if which != 0 {
                    // `rbp` has its own place.
                    out[*SAVED.get(which).filter(|&&r| r != RBP)?] = word(memory, from.wrapping_add(u64::from(n) * 8))?;
                }
            }
            (out[RBP], out[RIP], out[RSP]) = (word(memory, frame)?, word(memory, frame.wrapping_add(8))?, frame.wrapping_add(16));
        }
        // No such frame: how large it is is here, or in the function's code.
        kind @ (2 | 3) => {
            let size = match kind {
                2 => part(16, 0xff) * 8,
                _ => u64::from(half(memory, start + part(16, 0xff))?) + part(13, 7) * 8,
            };
            let count = part(10, 7) as usize;
            let mut at = r[RSP].wrapping_add(size).wrapping_sub(8 + 8 * count as u64);
            for which in order(count, part(0, 0x3ff) as usize)? {
                out[which] = word(memory, at)?;
                at = at.wrapping_add(8);
            }
            (out[RIP], out[RSP]) = (word(memory, at)?, at.wrapping_add(8));
        }
        _ => return None,
    }
    Some(out)
}

/// Which `count` of the six registers were saved, by the number of their order
/// among all that are possible.
fn order(count: usize, mut number: usize) -> Option<Vec<usize>> {
    let weights: &[usize] = match count {
        0 => &[],
        1 => &[1],
        2 => &[5, 1],
        3 => &[20, 4, 1],
        4 => &[60, 12, 3, 1],
        5 => &[120, 24, 6, 2, 1],
        6 => &[120, 24, 6, 2, 1, 1],
        _ => return None,
    };
    let mut left: Vec<usize> = SAVED[1..].into();
    let mut out = Vec::new();
    for (n, weight) in weights.iter().enumerate() {
        let which = if count == 6 && n == 5 { 0 } else { number / weight };
        number -= which * weight;
        if which >= left.len() {
            return None;
        }
        out.push(left.remove(which));
    }
    Some(out)
}

/// Where a register's value before the call is.
#[derive(Clone, Copy)]
enum Place {
    Same,
    Unknown,
    /// So far from the frame's begin.
    At(i64),
    Is(i64),
    Register(usize),
}
#[derive(Clone)]
struct Row {
    /// The frame's begin: a register and how far from it.
    frame: (usize, i64),
    places: [Place; 17],
}

fn step_dwarf<M: Memory>(memory: &M, d: &Described, r: &Registers) -> Option<Registers> {
    let first = Row { frame: (RSP, 8), places: [Place::Same; 17] };
    let mut row = first.clone();
    // It is the call that matters, which is before where it goes on.
    let until = r[RIP].checked_sub(1)?;
    let mut begin = first;
    follow(memory, d, d.common, None, &mut row, &begin)?;
    begin = row.clone();
    follow(memory, d, d.own, Some(until), &mut row, &begin)?;
    let frame = r[row.frame.0].wrapping_add_signed(row.frame.1);
    let mut out = *r;
    for (n, place) in row.places.iter().enumerate() {
        out[n] = match *place {
            Place::Same => r[n],
            Place::Unknown => 0,
            Place::At(by) => word(memory, frame.wrapping_add_signed(by))?,
            Place::Is(by) => frame.wrapping_add_signed(by),
            Place::Register(other) => r[other],
        };
    }
    out[RSP] = match row.places[RSP] {
        Place::Same => frame,
        _ => out[RSP],
    };
    out[RIP] = out[d.back as usize];
    Some(out)
}

fn follow<M: Memory>(memory: &M, d: &Described, (from, to): (u64, u64), until: Option<u64>, row: &mut Row, first: &Row) -> Option<()> {
    let mut read = Reader { memory, at: from };
    let (mut at, mut kept) = (d.function.start, Vec::new());
    let register = |n: u64| usize::try_from(n).ok().filter(|&n| n < 17);
    while read.at < to {
        let word = read.byte()?;
        let low = u64::from(word & 0x3f);
        let mut forward = 0;
        match word >> 6 {
            1 => forward = low,
            2 => row.places[register(low)?] = Place::At(read.number()? as i64 * d.by_data),
            3 => row.places[register(low)?] = first.places[register(low)?],
            _ => match low {
                0 => {}
                1 => at = u64::from_le_bytes(read.take()?),
                2 => forward = read.byte()?.into(),
                3 => forward = u16::from_le_bytes(read.take()?).into(),
                4 => forward = u32::from_le_bytes(read.take()?).into(),
                5 => row.places[register(read.number()?)?] = Place::At(read.number()? as i64 * d.by_data),
                6 => {
                    let n = register(read.number()?)?;
                    row.places[n] = first.places[n];
                }
                7 => row.places[register(read.number()?)?] = Place::Unknown,
                8 => row.places[register(read.number()?)?] = Place::Same,
                9 => row.places[register(read.number()?)?] = Place::Register(register(read.number()?)?),
                10 => kept.push(row.clone()),
                11 => *row = kept.pop()?,
                12 => row.frame = (register(read.number()?)?, read.number()? as i64),
                13 => row.frame.0 = register(read.number()?)?,
                14 => row.frame.1 = read.number()? as i64,
                17 => row.places[register(read.number()?)?] = Place::At(read.signed()? * d.by_data),
                18 => row.frame = (register(read.number()?)?, read.signed()? * d.by_data),
                19 => row.frame.1 = read.signed()? * d.by_data,
                20 => row.places[register(read.number()?)?] = Place::Is(read.number()? as i64 * d.by_data),
                21 => row.places[register(read.number()?)?] = Place::Is(read.signed()? * d.by_data),
                0x2e => {
                    read.number()?;
                }
                // Little programs of its own: only code written by hand has them.
                _ => return None,
            },
        }
        at = at.checked_add(forward.checked_mul(d.by_code)?)?;
        if until.is_some_and(|until| at > until) {
            break;
        }
    }
    Some(())
}

/// What a function in C++ does where something is thrown through it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Landing {
    /// Where that goes on; 0 for nowhere.
    pub at: u64,
    /// What it asks, one after the other.
    pub asks: Vec<Ask>,
}
/// A number the function knows it by, and what is taken: the address of a
/// type's description, or 0 for anything.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ask {
    /// It only has to clean up.
    Clean,
    Catch { number: i64, kind: u64 },
    /// Whatever is not one of these.
    Not { number: i64, kinds: Vec<u64> },
}

/// `language` is the function's table, `at` where in it something is thrown.
/// None if the table is damaged; `Ok(None)` if nothing may be thrown there.
pub fn landing<M: Memory>(memory: &M, start: u64, language: u64, at: u64) -> Option<Option<Landing>> {
    let mut read = Reader { memory, at: language };
    let form = read.byte()?;
    let base = if form == OMIT { start } else { read.pointer(form)? };
    let kinds_form = read.byte()?;
    let kinds = if kinds_form == OMIT {
        0
    } else {
        let by = read.number()?;
        read.at + by
    };
    let calls_form = read.byte()?;
    let length = read.number()?;
    let end = read.at.checked_add(length)?;
    let by = at.checked_sub(start)?;
    let size = match kinds_form & 15 {
        2 | 10 => 2,
        3 | 11 => 4,
        _ => 8,
    };
    let kind = |n: u64| Reader { memory, at: kinds.checked_sub(n.checked_mul(size)?)? }.pointer(kinds_form);
    while read.at < end {
        let [from, many, to] = [read.pointer(calls_form & 15)?, read.pointer(calls_form & 15)?, read.pointer(calls_form & 15)?];
        let action = read.number()?;
        if by < from {
            break;
        }
        if by >= from + many {
            continue;
        }
        let mut landing = Landing { at: if to == 0 { 0 } else { base + to }, asks: Vec::new() };
        if to == 0 {
            return Some(Some(landing));
        }
        if action == 0 {
            landing.asks.push(Ask::Clean);
            return Some(Some(landing));
        }
        let mut next = end + action - 1;
        // No function has more.
        for _ in 0..4096 {
            let mut one = Reader { memory, at: next };
            let number = one.signed()?;
            let place = one.at;
            let by = one.signed()?;
            landing.asks.push(match number {
                0 => Ask::Clean,
                1.. => Ask::Catch { number, kind: kind(number as u64)? },
                _ => {
                    let mut list = Reader { memory, at: kinds.checked_add(number.unsigned_abs() - 1)? };
                    let mut all = Vec::new();
                    loop {
                        match list.number()? {
                            0 => break,
                            n => all.push(kind(n)?),
                        }
                    }
                    Ask::Not { number, kinds: all }
                }
            });
            if by == 0 {
                return Some(Some(landing));
            }
            next = place.wrapping_add_signed(by);
        }
        return None;
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    /// Bytes from an address on.
    struct Parts(Vec<(u64, Vec<u8>)>);
    impl Memory for Parts {
        fn bytes<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
            self.0.iter().find_map(|(from, bytes)| bytes.get(usize::try_from(at.checked_sub(*from)?).ok()?..)?.get(..N)?.try_into().ok())
        }
    }
    fn halves(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    fn words(words: &[u64]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    const BASE: u64 = 0x1_0000_0000;
    const SHORT: u64 = BASE + 0x8000;
    const DWARF: u64 = BASE + 0x9000;
    const STACK: u64 = 0x7000;

    fn registers(ip: u64, sp: u64, bp: u64) -> Registers {
        let mut r = [0; 17];
        (r[RIP], r[RSP], r[RBP], r[RBX]) = (ip, sp, bp, 33);
        r
    }

    #[test]
    fn the_short_table_is_read() {
        // One common code, one personality, a page of each kind.
        let common = 0x0100_0000 | 2 << 16 | 1 | 2 << 3;
        let with = 0x5200_0000 | 3 << 16 | 1 << 10;
        let mut table = halves(&[1, 28, 1, 32, 1, 36, 3]);
        table.extend(halves(&[common, 0x4000]));
        table.extend(halves(&[0x100, 80, 72, 0x300, 112, 80, 0x500, 0, 80]));
        table.extend(halves(&[0x120, 0x7000]));
        assert_eq!(table.len(), 80);
        // Shortened: three functions, whose codes are the common one and its own.
        table.extend(halves(&[3, 12 | 3 << 16, 24 | 1 << 16, 0, 0x0100_0020, 0x80, with, 0]));
        assert_eq!(table.len(), 112);
        table.extend(halves(&[2, 8 | 2 << 16, 0x300, 0x0201_0000, 0x340, 0]));
        let memory = Parts(vec![(SHORT, table.clone()), (BASE + 0x4000, words(&[0x1234]))]);
        let tables = Tables { base: BASE, sorted: (0, 0), short: (SHORT, table.len() as u64), dwarf: (DWARF, 0) };
        let at = |by: u64| find(&memory, &tables, BASE + by);
        assert_eq!(at(0x110).map(|f| (f.start - BASE, f.personality, f.how)), Some((0x100, 0, How::Short(common))));
        let one = at(0x17f).unwrap();
        assert_eq!((one.start - BASE, one.personality, one.language - BASE, one.how), (0x120, 0x1234, 0x7000, How::Short(with)));
        assert_eq!(at(0x2ff).unwrap().start, BASE + 0x180);
        assert_eq!(at(0x33f).unwrap().start, BASE + 0x300);
        assert_eq!([at(0xff), at(0x340), at(0x500)], [None; 3]);
        for cut in 0..table.len() {
            let memory = Parts(vec![(SHORT, table[..cut].into())]);
            for by in [0x100, 0x130, 0x310] {
                let _ = find(&memory, &tables, BASE + by);
            }
        }
    }

    #[test]
    fn frames_are_left() {
        // rbx and r12 below rbp: at -16 and -8.
        let memory = Parts(vec![(STACK, words(&[1, 2, 3, 4, 5, 6, 7, 8])), (BASE + 0x20, halves(&[64]))]);
        let r = step_short(&memory, 0x0102_0000 | 1 | 2 << 3, 0, &registers(9, STACK, STACK + 24)).unwrap();
        assert_eq!((r[RBX], r[12], r[RBP], r[RIP], r[RSP]), (2, 3, 4, 5, STACK + 40));
        // 24 bytes with one register, the last of six, which is rbp.
        let r = step_short(&memory, 0x0203_0000 | 1 << 10 | 5, 0, &registers(9, STACK, 0)).unwrap();
        assert_eq!((r[RBP], r[RIP], r[RSP], r[RBX]), (2, 3, STACK + 24, 33));
        // 64 bytes, as the code at 0x20 says, less eight that it does not.
        let memory2 = Parts(vec![(STACK, words(&[1, 2, 3, 4, 5, 6, 7, 8, 9])), (BASE + 0x20, halves(&[56]))]);
        let r = step_short(&memory2, 0x0320_0000 | 1 << 13, BASE, &registers(9, STACK, 0)).unwrap();
        assert_eq!((r[RIP], r[RSP]), (8, STACK + 64));
        assert_eq!(step_short(&memory, 0x0100_0000, 0, &registers(9, STACK, 1)), None);
    }

    #[test]
    fn every_order_is_another() {
        for (count, most) in [(1, 6), (2, 30), (3, 120), (4, 360), (5, 720), (6, 720)] {
            let mut all: Vec<_> = (0..most).map(|n| order(count, n).unwrap()).collect();
            all.sort();
            all.dedup();
            assert_eq!(all.len(), most, "{count}");
            assert!(order(count, most).is_none_or(|o| o.len() == count));
        }
        assert_eq!(order(2, 0), Some(vec![RBX, 12]));
        assert_eq!(order(3, 119), Some(vec![RBP, 15, 14]));
        assert_eq!(order(7, 0), None);
    }

    /// One function of 0x40 bytes at 0x600: `push rbp; mov rbp, rsp; push rbx`.
    fn dwarf() -> Vec<u8> {
        let mut table = halves(&[28, 0]);
        table.extend(b"\x01zPLR\0\x01\x78\x10\x07\x9b");
        let place = DWARF + table.len() as u64;
        table.extend(((BASE + 0x4000).wrapping_sub(place) as u32).to_le_bytes());
        table.extend(b"\x10\x10\x0c\x07\x08\x90\x01");
        table.resize(32, 0);
        // Its length has to say the same.
        let length = table.len() as u32 - 4;
        table[..4].copy_from_slice(&length.to_le_bytes());
        let own = table.len();
        table.extend(halves(&[0, own as u32 + 4]));
        table.extend((BASE + 0x600).wrapping_sub(DWARF + table.len() as u64).to_le_bytes());
        table.extend(0x40u64.to_le_bytes());
        table.push(8);
        table.extend((BASE + 0x7000).wrapping_sub(DWARF + table.len() as u64).to_le_bytes());
        table.extend(b"\x41\x0e\x10\x86\x02\x43\x0d\x06\x41\x83\x03\x5b\x0a\x0c\x07\x08\xc6\x41\x0b");
        while !table.len().is_multiple_of(4) {
            table.push(0);
        }
        let length = (table.len() - own - 4) as u32;
        table[own..own + 4].copy_from_slice(&length.to_le_bytes());
        table.extend([0; 4]);
        table
    }

    #[test]
    fn dwarf_is_followed() {
        let table = dwarf();
        let stack = words(&[1, 2, 3, 4, 5, 6]);
        let below = words(&[8, 9]);
        let memory = Parts(vec![(DWARF, table.clone()), (BASE + 0x4000, words(&[0x1234])), (STACK, stack.clone()), (STACK - 16, below)]);
        let tables = Tables { base: BASE, sorted: (0, 0), short: (0, 0), dwarf: (DWARF, table.len() as u64) };
        let one = find(&memory, &tables, BASE + 0x63f).unwrap();
        assert_eq!((one.start, one.personality, one.language), (BASE + 0x600, 0x1234, BASE + 0x7000));
        assert_eq!(find(&memory, &tables, BASE + 0x640), None);
        let at = |by: u64, sp: u64, bp: u64| {
            let r = step(&memory, &tables, &one, &registers(BASE + 0x600 + by, sp, bp)).unwrap();
            (r[RIP], r[RSP] - STACK, r[RBP], r[RBX])
        };
        // Before anything, after `push rbp`, with the frame, and with rbx.
        assert_eq!(at(1, STACK, 77), (1, 8, 77, 33));
        assert_eq!(at(2, STACK, 77), (2, 16, 1, 33));
        assert_eq!(at(5, 0, STACK), (2, 16, 1, 33));
        assert_eq!(at(0x10, 0, STACK + 16), (4, 32, 3, 2));
        // At its end the frame is gone, and behind that it is there again.
        assert_eq!(at(0x21, STACK, 77), (1, 8, 77, 8));
        assert_eq!(at(0x22, 0, STACK + 16), (4, 32, 3, 2));
        for at in 0..table.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut table = table.clone();
                table[at] = value;
                let memory = Parts(vec![(DWARF, table), (STACK, stack.clone())]);
                if let Some(one) = find(&memory, &tables, BASE + 0x610) {
                    let _ = step(&memory, &tables, &one, &registers(BASE + 0x610, STACK, STACK));
                }
            }
        }
    }

    #[test]
    fn a_sorted_list_says_where() {
        let table = dwarf();
        let list = DWARF + 0x1000;
        // Three functions; only the middle one's description is there.
        let from = |to: u64| to.wrapping_sub(list) as u32;
        let own = DWARF + 32;
        let head = halves(&[0, 0, 3, from(BASE + 0x500), from(DWARF + 0x800), from(BASE + 0x600), from(own), from(BASE + 0x700), from(DWARF + 0x900)]);
        let memory = Parts(vec![(DWARF, table), (list, head), (BASE + 0x4000, words(&[0x1234]))]);
        let tables = Tables { base: BASE, sorted: (list, 3), short: (0, 0), dwarf: (DWARF, 0x1000) };
        let at = |by: u64| find(&memory, &tables, BASE + by).map(|one| one.start - BASE);
        assert_eq!([0x4ff, 0x500, 0x600, 0x63f, 0x640, 0x700].map(at), [None, None, Some(0x600), Some(0x600), None, None]);
    }

    #[test]
    fn a_function_says_what_it_takes() {
        // Two calls: the first catches kind 1, or anything; the second cleans up.
        // Two kinds, written before where they are counted from.
        let calls = [0x10, 0x10, 0x80, 1, 0x20, 8, 0x90, 0, 0x30, 8, 0xa0, 5, 0x40, 4, 0, 0];
        let calls: Vec<u8> = calls.iter().flat_map(|&n: &u8| if n < 0x80 { vec![n] } else { vec![n & 0x7f | 0x80, n >> 7] }).collect();
        let actions = [1, 1, 2, 0, 0x7f, 0];
        let mut table = vec![OMIT, 0, 0, 1, calls.len() as u8];
        table.extend(&calls);
        table.extend(actions);
        table.extend(words(&[0, 0x5555]));
        table[2] = table.len() as u8 - 3;
        table.extend([1, 2, 0]);
        let memory = Parts(vec![(BASE, table.clone())]);
        let at = |by: u64| landing(&memory, 0x1000, BASE, 0x1000 + by).unwrap();
        assert_eq!(at(0x18), Some(Landing { at: 0x1080, asks: vec![Ask::Catch { number: 1, kind: 0x5555 }, Ask::Catch { number: 2, kind: 0 }] }));
        assert_eq!(at(0x20), Some(Landing { at: 0x1090, asks: vec![Ask::Clean] }));
        assert_eq!(at(0x30), Some(Landing { at: 0x10a0, asks: vec![Ask::Not { number: -1, kinds: vec![0x5555, 0] }] }));
        assert_eq!(at(0x40), Some(Landing::default()));
        assert_eq!([at(0), at(0x29), at(0x50)], [None, None, None]);
        for place in 0..table.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut table = table.clone();
                table[place] = value;
                let memory = Parts(vec![(BASE, table)]);
                for by in [0, 0x18, 0x20, 0x30, 0x40] {
                    let _ = landing(&memory, 0x1000, BASE, 0x1000 + by);
                }
            }
        }
    }
}
