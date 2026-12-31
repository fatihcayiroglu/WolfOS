//! How a method is called whose words are only known as the runtime writes them:
//! where each lies among the registers and on the stack of an x86-64 processor.

use alloc::{string::String, vec::Vec};

/// Where eight bytes of a word are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// One of the six for whole numbers and addresses.
    Whole(usize),
    /// One of the eight for others.
    Real(usize),
    /// So many bytes into what is on the stack.
    Stack(usize),
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Word {
    /// As it is written, without where it lies.
    pub said: String,
    pub size: usize,
    pub lies: usize,
    /// Each eight bytes of it.
    pub at: Vec<Place>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub words: Vec<Word>,
    /// What comes back: in the same registers, but `Whole(0)` and `Whole(1)` are
    /// the two of answers.
    pub gives: Word,
    /// It is written where the first register points instead.
    pub gives_there: bool,
    /// How many bytes are on the stack.
    pub stack: usize,
}

/// What eight bytes hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Nothing,
    Real,
    Whole,
    /// A `long double`, which is never in these registers.
    Long,
}
struct Read<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
}
/// How large it is, how it lies, and what is in it, by place.
struct Laid {
    size: usize,
    lies: usize,
    of: Vec<(usize, Kind)>,
}
/// The largest that is looked at. Larger ones are of no program.
const MOST: usize = 1 << 20;

impl Read<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let one = self.peek()?;
        self.at += 1;
        Some(one)
    }
    fn number(&mut self) -> usize {
        let mut value = 0usize;
        while let Some(digit @ b'0'..=b'9') = self.peek() {
            value = value.saturating_mul(10).saturating_add((digit - b'0').into());
            self.at += 1;
        }
        value
    }
    fn quoted(&mut self) {
        if self.peek() == Some(b'"') {
            self.at += 1;
            while self.next().is_some_and(|one| one != b'"') {}
        }
    }
    /// Only for who reads it: what is `const`, comes back and so on.
    fn said_besides(&mut self) {
        while matches!(self.peek(), Some(b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A' | b'j')) {
            self.at += 1;
        }
    }
    fn one(&mut self) -> Option<Laid> {
        self.said_besides();
        self.depth += 1;
        if self.depth > 32 {
            return None;
        }
        let simple = |size, kind| Laid { size, lies: size.max(1), of: alloc::vec![(0, kind)] };
        let laid = match self.next()? {
            b'c' | b'C' | b'B' => simple(1, Kind::Whole),
            b's' | b'S' => simple(2, Kind::Whole),
            b'i' | b'I' => simple(4, Kind::Whole),
            b'l' | b'L' | b'q' | b'Q' | b'*' | b':' | b'#' => simple(8, Kind::Whole),
            b't' | b'T' => Laid { size: 16, lies: 16, of: alloc::vec![(0, Kind::Whole), (8, Kind::Whole)] },
            b'f' => simple(4, Kind::Real),
            b'd' => simple(8, Kind::Real),
            b'D' => simple(16, Kind::Long),
            b'v' => Laid { size: 0, lies: 1, of: Vec::new() },
            b'@' => {
                // A block, or the name of its class.
                if self.peek() == Some(b'?') {
                    self.at += 1;
                    if self.peek() == Some(b'<') {
                        self.skip(b'<', b'>')?;
                    }
                }
                self.quoted();
                simple(8, Kind::Whole)
            }
            b'^' => {
                if self.peek() == Some(b'?') {
                    self.at += 1;
                } else {
                    self.one()?;
                }
                simple(8, Kind::Whole)
            }
            b'[' => {
                let count = self.number();
                let one = self.one()?;
                (self.next()? == b']').then_some(())?;
                let size = one.size.checked_mul(count).filter(|&size| size <= MOST)?;
                // Beyond the second eight bytes nobody asks what is there.
                let near = count.min(17);
                Laid { size, lies: one.lies, of: (0..near).flat_map(|n| one.of.iter().map(move |&(at, kind)| (n * one.size + at, kind))).collect() }
            }
            open @ (b'{' | b'(') => {
                let close = if open == b'{' { b'}' } else { b')' };
                loop {
                    match self.next()? {
                        b'=' => break,
                        one if one == close => return self.done(Laid { size: 0, lies: 1, of: Vec::new() }),
                        _ => {}
                    }
                }
                let mut whole = Laid { size: 0, lies: 1, of: Vec::new() };
                while self.peek()? != close {
                    self.quoted();
                    let part = self.one()?;
                    let at = if open == b'(' { 0 } else { whole.size.next_multiple_of(part.lies) };
                    whole.size = whole.size.max(at + part.size);
                    whole.lies = whole.lies.max(part.lies);
                    if whole.size > MOST || whole.of.len() > 4096 {
                        return None;
                    }
                    whole.of.extend(part.of.into_iter().map(|(from, kind)| (at + from, kind)));
                }
                self.at += 1;
                whole.size = whole.size.next_multiple_of(whole.lies);
                whole
            }
            _ => return None,
        };
        self.done(laid)
    }
    fn done(&mut self, laid: Laid) -> Option<Laid> {
        self.depth -= 1;
        Some(laid)
    }
    fn skip(&mut self, open: u8, close: u8) -> Option<()> {
        let mut deep = 0;
        loop {
            let one = self.next()?;
            if one == open {
                deep += 1;
            } else if one == close {
                deep -= 1;
                if deep == 0 {
                    return Some(());
                }
            }
        }
    }
    /// One of the call's, with where it lay on older processors after it.
    fn word(&mut self) -> Option<(String, Laid)> {
        let from = self.at;
        let laid = self.one()?;
        let said = core::str::from_utf8(&self.text[from..self.at]).ok()?.into();
        if self.peek() == Some(b'-') || self.peek() == Some(b'+') {
            self.at += 1;
        }
        self.number();
        Some((said, laid))
    }
}
/// What each eight bytes are, or none if it is always in memory.
fn kinds(laid: &Laid) -> Option<Vec<Kind>> {
    if laid.size > 16 || laid.size == 0 {
        return None;
    }
    let mut all = alloc::vec![Kind::Nothing; laid.size.div_ceil(8)];
    for &(at, kind) in &laid.of {
        match kind {
            Kind::Long => return None,
            Kind::Whole => all[at / 8] = Kind::Whole,
            _ if all[at / 8] == Kind::Nothing => all[at / 8] = kind,
            _ => {}
        }
    }
    Some(all)
}
/// How large what is written so is, and how it lies.
pub fn size_of(said: &[u8]) -> Option<(usize, usize)> {
    Read { text: said, at: 0, depth: 0 }.one().map(|laid| (laid.size, laid.lies))
}

impl Call {
    /// `types` is what comes back, then the object, the name, and what else there is.
    pub fn read(types: &[u8]) -> Option<Self> {
        let mut read = Read { text: types, at: 0, depth: 0 };
        let (said, laid) = read.word()?;
        let mut call = Self::default();
        call.gives = Word { said, size: laid.size, lies: laid.lies, at: Vec::new() };
        match kinds(&laid) {
            // A `long double` comes back in a register of its own.
            None if laid.size == 0 || laid.of.len() == 1 => {}
            None => call.gives_there = true,
            Some(all) => {
                let (mut whole, mut real) = (0, 0);
                for kind in all {
                    let next = if kind == Kind::Whole { &mut whole } else { &mut real };
                    call.gives.at.push(if kind == Kind::Whole { Place::Whole(*next) } else { Place::Real(*next) });
                    *next += 1;
                }
            }
        }
        let (mut whole, mut real) = (usize::from(call.gives_there), 0);
        while read.at < read.text.len() {
            let (said, laid) = read.word()?;
            if laid.size == 0 && laid.of.is_empty() && said.ends_with('v') {
                return None;
            }
            let mut at = Vec::new();
            let all = kinds(&laid);
            let of = |wanted| all.iter().flatten().filter(|&&kind| (kind == Kind::Whole) == wanted).count();
            if all.is_some() && whole + of(true) <= 6 && real + of(false) <= 8 {
                for kind in all.into_iter().flatten() {
                    if kind == Kind::Whole {
                        at.push(Place::Whole(whole));
                        whole += 1;
                    } else {
                        at.push(Place::Real(real));
                        real += 1;
                    }
                }
            } else {
                call.stack = call.stack.next_multiple_of(laid.lies.max(8));
                at.extend((0..laid.size.div_ceil(8)).map(|n| Place::Stack(call.stack + n * 8)));
                call.stack += laid.size.next_multiple_of(8);
            }
            call.words.push(Word { said, size: laid.size, lies: laid.lies, at });
        }
        (call.words.len() < 256).then_some(call)
    }
}

#[cfg(test)]
mod tests {
    use super::{Place::*, *};
    fn places(types: &str) -> Vec<Vec<Place>> {
        Call::read(types.as_bytes()).unwrap().words.into_iter().map(|word| word.at).collect()
    }
    #[test]
    fn words_are_where_a_compiler_puts_them() {
        assert_eq!(places("v24@0:8@16"), [[Whole(0)], [Whole(1)], [Whole(2)]]);
        assert_eq!(places("v32@0:8d16i24"), [[Whole(0)], [Whole(1)], [Real(0)], [Whole(2)]]);
        // An area is in memory, a place in two registers, a range in two others.
        assert_eq!(places("v@:{CGRect={CGPoint=dd}{CGSize=dd}}@"), [alloc::vec![Whole(0)], alloc::vec![Whole(1)], alloc::vec![Stack(0), Stack(8), Stack(16), Stack(24)], alloc::vec![Whole(2)]]);
        assert_eq!(places("v@:{CGPoint=dd}{_NSRange=QQ}"), [alloc::vec![Whole(0)], alloc::vec![Whole(1)], alloc::vec![Real(0), Real(1)], alloc::vec![Whole(2), Whole(3)]]);
        // Two short ones are in one.
        assert_eq!(places("v@:{P=ff}{Q=fi}")[2..], [[Real(0)], [Whole(2)]]);
    }
    #[test]
    fn what_does_not_fit_is_on_the_stack_and_later_ones_may_still_fit() {
        let call = Call::read(b"v@:@@@{_NSRange=QQ}@d").unwrap();
        assert_eq!(call.words[5].at, [Stack(0), Stack(8)]);
        assert_eq!((call.words[6].at.as_slice(), call.words[7].at.as_slice(), call.stack), (&[Whole(5)][..], &[Real(0)][..], 16));
        let long = Call::read(b"v@:@@@@@D").unwrap();
        assert_eq!((long.words[6].at.as_slice(), long.words[7].at.as_slice(), long.stack), (&[Stack(0)][..], &[Stack(16), Stack(24)][..], 32));
    }
    #[test]
    fn what_comes_back() {
        assert!(Call::read(b"v@:").unwrap().gives.at.is_empty());
        assert_eq!(Call::read(b"{CGSize=dd}@:").unwrap().gives.at, [Real(0), Real(1)]);
        assert_eq!(Call::read(b"{A=qd}@:").unwrap().gives.at, [Whole(0), Real(0)]);
        let area = Call::read(b"{CGRect={CGPoint=dd}{CGSize=dd}}@:").unwrap();
        assert!(area.gives_there && area.words[0].at == [Whole(1)]);
        let long = Call::read(b"D@:").unwrap();
        assert!(!long.gives_there && long.gives.at.is_empty() && long.gives.size == 16);
    }
    #[test]
    fn names_and_what_is_besides_are_passed_over() {
        let call = Call::read(b"Vv40@0:8r^{S=\"a\"i\"b\"[3c]}16@\"NSString\"24@?32").unwrap();
        assert_eq!(call.words.len(), 5);
        assert_eq!(call.words[3].said, "@\"NSString\"");
        assert_eq!(size_of(b"{S=\"a\"i\"b\"[3c]\"c\"(u=sd)}"), Some((16, 8)));
        assert_eq!(size_of(b"{Unknown}"), Some((0, 1)));
    }
    #[test]
    fn what_is_damaged_is_refused() {
        for bad in ["", "@:{", "v@:[9999999999999c]", "v@:{A={B={C=", "v@:v", "v@:!", "v@:@?<v@"] {
            assert_eq!(Call::read(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(Call::read(&[b'^'; 5000]), None);
        let whole = b"{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{_NSRange=QQ}16^{S=[4i]}32@?40";
        for at in 0..whole.len() {
            for byte in [0, b'{', b'}', b'[', b'9', b'"', b'v', 255] {
                let mut other = whole.to_vec();
                other[at] = byte;
                let _ = Call::read(&other);
            }
        }
    }
}
