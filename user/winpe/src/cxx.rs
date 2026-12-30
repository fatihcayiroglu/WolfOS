//! What a C++ compiler says of a function that can be left by an exception
//! (ADR-0520): which of its objects are alive where, which blocks take which
//! exceptions. Two compilers' versions of the same: `__CxxFrameHandler3`'s
//! tables, and `__CxxFrameHandler4`'s, which are packed.
//!
//! The tables are the image's: they are checked, and their sizes bounded.

use alloc::vec::Vec;

/// No object is alive, no block is open.
pub const EMPTY: i32 = -1;
/// More than any function has; a table that says more is damaged.
const MOST: usize = 1 << 16;

/// How something is ended when its state is left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Nothing,
    /// A piece of the function, called with the function's frame.
    Piece(u32),
    /// A destructor, called with the object this far in the frame.
    Object(u32, u32),
    /// Likewise, with what the word there points to.
    Pointer(u32, u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    /// The state after this one is left.
    pub to: i32,
    pub action: Action,
}

/// One `catch`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Catch {
    /// `CONST`, `REFERENCE` and so on.
    pub how: u32,
    /// The type it takes; 0: any.
    pub kind: u32,
    /// Where in the frame the exception goes; 0: nowhere.
    pub object: i32,
    pub at: u32,
    /// Where the frame's address is in this piece's own frame.
    pub frame: u32,
    /// Where to go on, if the piece says only which.
    pub next: Vec<u32>,
}

/// `try`, and the states its `catch`es have.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Try {
    pub low: i32,
    pub high: i32,
    pub catch_high: i32,
    pub catches: Vec<Catch>,
}
impl Try {
    fn holds(&self, state: i32) -> bool {
        (self.low..=self.high).contains(&state)
    }
    fn catching(&self, state: i32) -> bool {
        self.high < state && state <= self.catch_high
    }
}

pub const CONST: u32 = 1;
pub const VOLATILE: u32 = 2;
pub const UNALIGNED: u32 = 4;
pub const REFERENCE: u32 = 8;
/// `catch (...)` that takes C++'s exceptions only.
pub const CXX_ONLY: u32 = 0x40;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Function {
    pub states: Vec<State>,
    pub tries: Vec<Try>,
    /// From which address on it is in which state.
    pub places: Vec<(u32, i32)>,
    /// Exceptions that are not C++'s are none of its business.
    pub cxx_only: bool,
    /// An exception must not leave it.
    pub closed: bool,
    /// It is a `catch` with tables of its own, and where its frame has the
    /// address of the function's.
    pub piece: Option<u32>,
}

fn u32_at(image: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(image.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn count(n: u32) -> Option<usize> {
    Some(n as usize).filter(|&n| n <= MOST)
}

/// The tables `__CxxFrameHandler3` is given in x86-64 programs.
pub fn read(image: &[u8], at: u32) -> Option<Function> {
    read_from(image, at, None)
}
/// The same in x86 programs, where they have addresses in the image at `base`.
/// The state is on the stack there and no table says it; the pieces have the
/// function's own frame.
pub fn read_short(image: &[u8], at: u32, base: u32) -> Option<Function> {
    read_from(image, at, Some(base))
}
fn read_from(image: &[u8], at: u32, short: Option<u32>) -> Option<Function> {
    let place = |address: u32| if address == 0 { 0 } else { address.wrapping_sub(short.unwrap_or(0)) };
    let word = |n: usize| u32_at(image, at as usize + 4 * n);
    let magic = word(0)? & 0x1fff_ffff;
    if !(0x1993_0520..=0x1993_0522).contains(&magic) {
        return None;
    }
    let row = |table: u32, n: usize, words: usize| move |k: usize| u32_at(image, table as usize + 4 * (n * words + k));
    let states = (0..count(word(1)?)?).map(|n| {
        let part = row(place(word(2)?), n, 2);
        let action = match place(part(1)?) {
            0 => Action::Nothing,
            at => Action::Piece(at),
        };
        Some(State { to: part(0)? as i32, action })
    });
    let tries = (0..count(word(3)?)?).map(|n| {
        let part = row(place(word(4)?), n, 5);
        let catches = (0..count(part(3)?)?).map(|n| {
            let part = row(place(part(4)?), n, if short.is_some() { 4 } else { 5 });
            let frame = if short.is_some() { 0 } else { part(4)? };
            Some(Catch { how: part(0)?, kind: place(part(1)?), object: part(2)? as i32, at: place(part(3)?), frame, next: Vec::new() })
        });
        Some(Try { low: part(0)? as i32, high: part(1)? as i32, catch_high: part(2)? as i32, catches: catches.collect::<Option<_>>()? })
    });
    let places = (0..if short.is_some() { 0 } else { count(word(5)?)? }).map(|n| {
        let part = row(word(6)?, n, 2);
        Some((part(0)?, part(1)? as i32))
    });
    let flags = if magic >= 0x1993_0522 { word(if short.is_some() { 8 } else { 9 })? } else { 0 };
    let function = Function {
        states: states.collect::<Option<_>>()?,
        tries: tries.collect::<Option<_>>()?,
        places: places.collect::<Option<_>>()?,
        cxx_only: flags & 1 != 0,
        closed: flags & 4 != 0,
        piece: None,
    };
    function.sound().then_some(function)
}

/// Bytes read one after the other.
struct Packed<'a> {
    image: &'a [u8],
    at: usize,
}
impl Packed<'_> {
    fn byte(&mut self) -> Option<u8> {
        self.at += 1;
        self.image.get(self.at - 1).copied()
    }
    fn word(&mut self) -> Option<u32> {
        self.at += 4;
        u32_at(self.image, self.at - 4)
    }
    /// A number of one to five bytes: how many, the lowest bits say.
    fn number(&mut self) -> Option<u32> {
        let first = *self.image.get(self.at)?;
        let more = match first.trailing_ones() {
            n @ 0..=3 => n as usize,
            _ => {
                self.at += 1;
                return self.word();
            }
        };
        let mut bytes = [0; 4];
        bytes[..=more].copy_from_slice(self.image.get(self.at..self.at + more + 1)?);
        self.at += more + 1;
        Some(u32::from_le_bytes(bytes) >> (more + 1))
    }
}

/// The tables `__CxxFrameHandler4` is given, of the function that begins at
/// `begin`.
pub fn read_packed(image: &[u8], at: u32, begin: u32) -> Option<Function> {
    let from = |at: u32| Packed { image, at: at as usize };
    let mut head = from(at);
    let what = head.byte()?;
    let has = |bit: u8| what & bit != 0;
    if has(4) {
        head.number()?;
    }
    let mut function = Function { cxx_only: has(0x20), closed: has(0x40), ..Function::default() };
    if has(8) {
        let mut table = from(head.word()?);
        let states = count(table.number()?)?;
        let mut begins = Vec::new();
        for _ in 0..states {
            let here = table.at;
            begins.push(here);
            let first = table.number()?;
            // How far back the next state's row begins; before the first: none.
            let to = here.checked_sub((first >> 2) as usize).and_then(|to| begins.binary_search(&to).ok());
            let action = match first & 3 {
                0 => Action::Nothing,
                1 => Action::Object(table.word()?, table.number()?),
                2 => Action::Pointer(table.word()?, table.number()?),
                _ => Action::Piece(table.word()?),
            };
            function.states.push(State { to: to.map_or(EMPTY, |to| to as i32), action });
        }
    }
    if has(0x10) {
        let mut table = from(head.word()?);
        for _ in 0..count(table.number()?)? {
            let mut number = || table.number().map(|n| n as i32);
            let (low, high, catch_high) = (number()?, number()?, number()?);
            let mut list = from(table.word()?);
            let mut catches = Vec::new();
            for _ in 0..count(list.number()?)? {
                let what = list.byte()?;
                let how = if what & 1 != 0 { list.number()? } else { 0 };
                let kind = if what & 2 != 0 { list.word()? } else { 0 };
                let object = if what & 4 != 0 { list.number()? as i32 } else { 0 };
                let at = list.word()?;
                let next = (0..what >> 4 & 3).map(|_| if what & 8 != 0 { list.word() } else { list.number().map(|n| begin.wrapping_add(n)) });
                catches.push(Catch { how, kind, object, at, frame: 0, next: next.collect::<Option<_>>()? });
            }
            function.tries.push(Try { low, high, catch_high, catches });
        }
    }
    let mut places = head.word()?;
    if has(2) {
        // A function in several parts: a table for each.
        let mut table = from(places);
        places = 0;
        for _ in 0..count(table.number()?)? {
            let (part, its) = (table.word()?, table.word()?);
            if part == begin {
                places = its;
            }
        }
    }
    if places != 0 {
        let mut table = from(places);
        let mut at = begin;
        for _ in 0..count(table.number()?)? {
            at = at.wrapping_add(table.number()?);
            function.places.push((at, table.number()?.wrapping_sub(1) as i32));
        }
    }
    if has(1) {
        function.piece = Some(head.number()?);
    }
    function.sound().then_some(function)
}

impl Function {
    /// Every state and block is one that there is, and leaving states ends.
    fn sound(&self) -> bool {
        let known = |state: i32| state >= EMPTY && state < self.states.len() as i32;
        self.states.iter().enumerate().all(|(n, s)| s.to >= EMPTY && s.to < n as i32)
            && self.tries.iter().all(|t| t.low >= 0 && t.low <= t.high && t.high <= t.catch_high && known(t.catch_high))
            && self.places.iter().all(|p| known(p.1))
    }

    /// The state at `pc`.
    pub fn state(&self, pc: u32) -> i32 {
        self.places.iter().take_while(|p| p.0 <= pc).last().map_or(EMPTY, |p| p.1)
    }

    /// The block whose `catch` this state is in, the innermost.
    pub fn around(&self, state: i32) -> Option<usize> {
        let size = |n: &usize| self.tries[*n].catch_high - self.tries[*n].high;
        (0..self.tries.len()).filter(|&n| self.tries[n].catching(state)).min_by_key(size)
    }

    /// The piece that begins at `begin` is a `catch` of this function: where
    /// its frame has the address of the function's.
    pub fn frame_in(&self, begin: u32) -> Option<u32> {
        self.piece.or_else(|| self.tries.iter().flat_map(|t| &t.catches).find(|c| c.at == begin).map(|c| c.frame))
    }

    /// The blocks that are open in `state`, from the innermost out: only those
    /// of the same piece of the function, whose stack is still there. With
    /// `left`, the block whose `catch` runs, those around that one.
    pub fn open(&self, state: i32, left: Option<usize>) -> impl Iterator<Item = usize> {
        let piece = self.around(state);
        (0..self.tries.len()).filter(move |&n| {
            let t = &self.tries[n];
            let outside = left.is_none_or(|l| t.low <= self.tries[l].low && t.high >= self.tries[l].catch_high);
            t.holds(state) && outside && self.around(t.low) == piece
        })
    }

    /// The same where every piece has the function's own frame.
    pub fn open_short(&self, state: i32) -> impl Iterator<Item = usize> {
        (0..self.tries.len()).filter(move |&n| self.tries[n].holds(state))
    }

    /// The last state of this piece: leaving it leaves no more than this.
    pub fn floor(&self, state: i32) -> i32 {
        self.around(state).map_or(EMPTY, |n| self.tries[n].high)
    }

    /// What is ended on the way from `state` to `target`, in this order.
    pub fn leave(&self, state: i32, target: i32) -> impl Iterator<Item = Action> {
        let mut at = state;
        core::iter::from_fn(move || {
            if at <= target {
                return None;
            }
            let s = self.states.get(at as usize)?;
            at = s.to;
            Some(s.action)
        })
    }
}

/// One of the types a thrown object can be caught as.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Kind {
    pub what: u32,
    /// Where its type's description is.
    pub kind: u32,
    /// Where in the object it is: so far, and if the second is not negative,
    /// by the table it points to there, whose word at the third says how far.
    pub part: [i32; 3],
    pub size: u32,
    pub copy: u32,
}
/// It is copied as bytes.
pub const SIMPLE: u32 = 1;
/// Only a `catch` by reference takes it.
pub const BY_REFERENCE: u32 = 2;
/// Its copying function wants to be told that it makes the whole object.
pub const VIRTUAL: u32 = 4;

/// What is thrown: how it may be used, its destructor, and as what it can be
/// caught, the best first. In x86 programs `base` is the image's, whose
/// addresses are there; in others it is 0.
pub fn thrown(image: &[u8], at: u32, base: u32) -> Option<(u32, u32, Vec<Kind>)> {
    let word = |at: u32, n: usize| u32_at(image, at as usize + 4 * n);
    let place = |address: u32| if address == 0 { 0 } else { address.wrapping_sub(base) };
    let list = place(word(at, 3)?);
    let kinds = (0..count(word(list, 0)?)?).map(|n| {
        let at = place(word(list, 1 + n)?);
        let part = |n| word(at, n);
        Some(Kind {
            what: part(0)?, kind: place(part(1)?), part: [part(2)? as i32, part(3)? as i32, part(4)? as i32], size: part(5)?,
            copy: place(part(6)?),
        })
    });
    Some((word(at, 0)?, place(word(at, 1)?), kinds.collect::<Option<_>>()?))
}

/// The name in a type's description: two of the same name are the same.
pub fn name(image: &[u8], kind: u32) -> &[u8] {
    // Behind two addresses, of a program for the machine this is made for.
    let text = image.get((kind as usize).saturating_add(2 * size_of::<usize>())..).unwrap_or(&[]);
    text.split(|&b| b == 0).next().unwrap_or(&[])
}

/// Whether `catch` may take an object that was thrown to be used `thrown_as`,
/// as `kind`, whose type it names.
pub fn takes(catch: &Catch, thrown_as: u32, kind: &Kind) -> bool {
    (kind.what & BY_REFERENCE == 0 || catch.how & REFERENCE != 0)
        && [CONST, VOLATILE, UNALIGNED].iter().all(|bit| thrown_as & bit == 0 || catch.how & bit != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn words(all: &[u32]) -> Vec<u8> {
        all.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    /// `A a; try { B b; try { f(); } catch (int) { C c; f(); } } catch (...) {}`
    fn nested() -> Function {
        let part = |at, kind| Catch { how: 0, kind, object: 0, at, frame: 32, next: vec![] };
        let state = |to, at| State { to, action: if at == 0 { Action::Nothing } else { Action::Piece(at) } };
        Function {
            // 0 a; 1 outer try; 2 b; 3 inner try; 4 inner catch; 5 c; 6 outer catch
            states: vec![state(-1, 0xa0), state(0, 0), state(1, 0xb0), state(2, 0), state(2, 0), state(4, 0xc0), state(0, 0)],
            tries: vec![
                Try { low: 3, high: 3, catch_high: 5, catches: vec![part(0x500, 7)] },
                Try { low: 1, high: 5, catch_high: 6, catches: vec![part(0x600, 0)] },
            ],
            places: vec![(0x100, -1), (0x110, 0), (0x120, 2), (0x130, 3), (0x140, 0), (0x500, 4), (0x510, 5), (0x600, 6)],
            ..Function::default()
        }
    }

    #[test]
    fn only_blocks_whose_stack_is_there_take_an_exception() {
        let f = nested();
        assert!(f.sound());
        assert_eq!([0xff, 0x100, 0x135, 0x515, 0x700].map(|pc| f.state(pc)), [-1, -1, 3, 5, 6]);
        let open = |state, left| f.open(state, left).collect::<Vec<_>>();
        assert_eq!(open(3, None), [0, 1], "from the inside out");
        assert_eq!(open(2, None), [1]);
        // In the inner catch the outer block is open, but in the function's
        // own frame, not in the catch's.
        assert_eq!(open(5, None), []);
        assert_eq!(open(3, Some(0)), [1], "the block whose catch runs does not take it again");
        assert_eq!((open(6, None), open(1, Some(1))), (vec![], vec![]));
        assert_eq!((f.frame_in(0x500), f.frame_in(0x100)), (Some(32), None));
    }

    #[test]
    fn leaving_ends_objects_in_order_and_stops_at_the_piece() {
        let f = nested();
        let ended = |from, to| f.leave(from, to).filter(|a| *a != Action::Nothing).collect::<Vec<_>>();
        use Action::Piece;
        assert_eq!(ended(3, EMPTY), [Piece(0xb0), Piece(0xa0)]);
        assert_eq!(ended(3, 1), [Piece(0xb0)], "the outer catch takes it");
        assert_eq!(ended(5, f.floor(5)), [Piece(0xc0)], "what the catch itself made");
        assert_eq!((f.floor(5), f.floor(3)), (3, EMPTY));
    }

    #[test]
    fn tables_of_the_third_kind_are_read_and_checked() {
        let mut image = vec![0; 64];
        let states = image.len() as u32;
        image.extend(words(&[u32::MAX, 0, 0, 0x77, 0, 0]));
        let catches = image.len() as u32;
        image.extend(words(&[REFERENCE, 0x900, 0x28, 0x500, 0x38]));
        let tries = image.len() as u32;
        image.extend(words(&[1, 1, 2, 1, catches]));
        let places = image.len() as u32;
        image.extend(words(&[0x100, u32::MAX, 0x104, 1]));
        let at = image.len() as u32;
        image.extend(words(&[0x1993_0522, 3, states, 1, tries, 2, places, 0x20, 0, 1 | 4]));
        let f = read(&image, at).unwrap();
        assert_eq!(f.states[1], State { to: 0, action: Action::Piece(0x77) });
        assert_eq!(f.tries[0].catches, [Catch { how: REFERENCE, kind: 0x900, object: 0x28, at: 0x500, frame: 0x38, next: vec![] }]);
        assert_eq!((f.state(0x105), f.cxx_only, f.closed), (1, true, true));
        // Anything cut off, or a state that leads to itself, is refused.
        for cut in 0..image.len() { assert!(read(&image[..cut], at).is_none()); }
        image[states as usize + 8] = 1;
        assert!(read(&image, at).is_none());
        assert!(read(&image, 0).is_none());
        let mut many = image.clone();
        many[at as usize + 7] = 0x7f;
        assert!(read(&many, at).is_none());
    }

    #[test]
    fn tables_of_x86_have_addresses_and_shorter_rows() {
        const BASE: u32 = 0x40_0000;
        let mut image = vec![0; 64];
        let states = image.len() as u32;
        image.extend(words(&[u32::MAX, 0, 0, BASE + 0x77, 0, 0]));
        let catches = image.len() as u32;
        image.extend(words(&[REFERENCE, BASE + 0x900, -24i32 as u32, BASE + 0x500, 0, 0, 0, BASE + 0x600]));
        let tries = image.len() as u32;
        image.extend(words(&[1, 1, 2, 2, BASE + catches, 0, 2, 2, 0, 0]));
        let at = image.len() as u32;
        image.extend(words(&[0x1993_0522, 3, BASE + states, 2, BASE + tries, 9, 0, 0, 1]));
        let f = read_short(&image, at, BASE).unwrap();
        assert_eq!([0, 1, 2].map(|n| f.states[n].action), [Action::Nothing, Action::Piece(0x77), Action::Nothing]);
        assert_eq!(f.tries[0].catches, [
            Catch { how: REFERENCE, kind: 0x900, object: -24, at: 0x500, frame: 0, next: vec![] },
            Catch { how: 0, kind: 0, object: 0, at: 0x600, frame: 0, next: vec![] },
        ]);
        assert!(f.cxx_only && f.places.is_empty());
        // The frame is the function's own: the outer block takes what the inner
        // one's `catch` throws.
        assert_eq!((f.open_short(1).collect::<Vec<_>>(), f.open_short(2).collect::<Vec<_>>()), (vec![0, 1], vec![1]));
        for cut in 0..image.len() { assert!(read_short(&image[..cut], at, BASE).is_none()); }
    }

    fn packed(mut n: u32) -> Vec<u8> {
        for (more, bits) in [(0u32, 7), (1, 14), (2, 21), (3, 28)] {
            if n < 1 << bits {
                n = n << (more + 1) | ((1 << more) - 1);
                return n.to_le_bytes()[..=more as usize].to_vec();
            }
        }
        [&[15][..], &n.to_le_bytes()].concat()
    }

    #[test]
    fn packed_numbers_have_one_to_five_bytes() {
        for n in [0, 1, 127, 128, 16383, 16384, 1 << 20, 1 << 21, (1 << 28) - 1, 1 << 28, u32::MAX] {
            let bytes = packed(n);
            let mut from = Packed { image: &bytes, at: 0 };
            assert_eq!((from.number(), from.at), (Some(n), bytes.len()));
            assert_eq!(Packed { image: &bytes[..bytes.len() - 1], at: 0 }.number(), None);
        }
    }

    #[test]
    fn packed_tables_say_the_same() {
        let mut image = vec![0; 16];
        let states = image.len() as u32;
        // Three states: 0, then 1 and 2 that both lead to 0.
        image.extend(packed(3));
        let first = [packed(1 << 2 | 3), 0x70u32.to_le_bytes().to_vec()].concat();
        let second = [packed((first.len() as u32) << 2 | 1), 0x71u32.to_le_bytes().to_vec(), packed(0x48)].concat();
        let third = packed(((first.len() + second.len()) as u32) << 2);
        image.extend([first, second, third].concat());
        let catches = image.len() as u32;
        image.extend(packed(1));
        image.push(1 | 2 | 4 | 1 << 4);
        image.extend(packed(REFERENCE));
        image.extend(0x900u32.to_le_bytes());
        image.extend(packed(0x28));
        image.extend(0x500u32.to_le_bytes());
        image.extend(packed(0x44));
        let tries = image.len() as u32;
        image.extend([packed(1), packed(1), packed(1), packed(2)].concat());
        image.extend(catches.to_le_bytes());
        let places = image.len() as u32;
        image.extend([packed(3), packed(0), packed(0), packed(4), packed(1), packed(300), packed(2)].concat());
        let at = image.len() as u32;
        image.push(1 | 8 | 0x10 | 0x20);
        image.extend([states.to_le_bytes(), tries.to_le_bytes(), places.to_le_bytes()].concat());
        image.extend(packed(0x200));
        let f = read_packed(&image, at, 0x1000).unwrap();
        assert_eq!(f.states, [
            State { to: -1, action: Action::Piece(0x70) }, State { to: 0, action: Action::Object(0x71, 0x48) }, State { to: 0, action: Action::Nothing },
        ]);
        assert_eq!(f.tries, [Try { low: 1, high: 1, catch_high: 2, catches: vec![
            Catch { how: REFERENCE, kind: 0x900, object: 0x28, at: 0x500, frame: 0, next: vec![0x1044] },
        ] }]);
        assert_eq!(f.places, [(0x1000, -1), (0x1004, 0), (0x1130, 1)]);
        assert_eq!((f.cxx_only, f.closed, f.frame_in(0x1000)), (true, false, Some(0x200)));
        for cut in 0..image.len() { assert!(read_packed(&image[..cut], at, 0x1000).is_none()); }
    }

    #[test]
    fn a_thrown_object_is_caught_as_its_types() {
        let mut image = vec![0; 16];
        image.extend(b".................?AVfoo@@\0");
        image.resize(48, 0);
        image.extend(words(&[BY_REFERENCE, 16, 8, u32::MAX, 0, 24, 0x700]));
        let list = image.len() as u32;
        image.extend(words(&[1, 48]));
        let at = image.len() as u32;
        image.extend(words(&[CONST, 0x600, 0, list]));
        let (how, end, kinds) = thrown(&image, at, 0).unwrap();
        assert_eq!((how, end), (CONST, 0x600));
        assert_eq!(kinds, [Kind { what: BY_REFERENCE, kind: 16, part: [8, -1, 0], size: 24, copy: 0x700 }]);
        assert_eq!((name(&image, 16), name(&image, u32::MAX)), (&b".?AVfoo@@"[..], &b""[..]));
        let catch = |how| Catch { how, kind: 16, object: 0, at: 0, frame: 0, next: vec![] };
        assert_eq!([0, REFERENCE, CONST, CONST | REFERENCE].map(|how| takes(&catch(how), CONST, &kinds[0])), [false, false, false, true]);
        assert!(thrown(&image, at + 8, 0).is_none());
    }
}
