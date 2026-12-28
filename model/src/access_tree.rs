//! What a program's window is made of, for the screen reader and the
//! magnifier (ADR-0460): a list of its parts, each with its role, its name,
//! its value, its place and what it belongs to, and which one the keyboard
//! is on. A program sends it whole, in this form, little-endian:
//!
//! - a byte with the number of parts, one with the part the keyboard is on
//!   (`NONE` if on none) and two of 0;
//! - for each part `PART` bytes: role, state, the part it belongs to (`NONE`
//!   for the window; always one before it), the lengths of its name and its
//!   value, a 0, left, top, width, height in the window's units, and where in
//!   the value the cursor is, two bytes each;
//! - the names and values, one after another, as UTF-8.
//!
//! Nothing of it is believed before `Tree::check` found it whole. A password
//! has no value here: a list with one is refused, so that no secret ever
//! gets as far as the desktop.

use crate::unicode_text::acts;

pub const PARTS: usize = 64;
const HEAD: usize = 4;
pub const PART: usize = 16;
/// The longest list.
pub const BYTES: usize = HEAD + PARTS * PART + 2048;
pub const NONE: u8 = 0xff;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    Group = 1,
    Label,
    Button,
    Edit,
    Password,
    Check,
    List,
    Item,
    Menu,
    Slider,
    Heading,
    Picture,
}

const ROLES: [(Role, &str); 12] = [
    (Role::Group, "group"), (Role::Label, "label"), (Role::Button, "button"), (Role::Edit, "edit"), (Role::Password, "password"),
    (Role::Check, "check box"), (Role::List, "list"), (Role::Item, "item"), (Role::Menu, "menu"), (Role::Slider, "slider"),
    (Role::Heading, "heading"), (Role::Picture, "picture"),
];

impl Role {
    fn of(code: u8) -> Option<Self> {
        ROLES.get(usize::from(code).checked_sub(1)?).map(|&(role, _)| role)
    }

    /// The screen reader's word for it.
    pub fn name(self) -> &'static str {
        ROLES[self as usize - 1].1
    }
}

/// Bits of a part's state.
pub const CHECKED: u8 = 1;
pub const DISABLED: u8 = 2;
pub const SELECTED: u8 = 4;
/// A change of its value is said wherever the keyboard is.
pub const LIVE: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part<'t> {
    pub role: Role,
    pub state: u8,
    pub parent: Option<usize>,
    pub name: &'t str,
    pub value: &'t str,
    /// Left, top, width, height.
    pub place: (i16, i16, u16, u16),
    /// A byte of the value.
    pub cursor: usize,
}

/// Why a list is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not as long as it says.
    Length,
    /// A role, a state or a 0 that is none.
    Field,
    /// It belongs to itself or to one after it, or the keyboard is on one
    /// that is not there or can't be used.
    Order,
    /// A name or value that is no text, or that would act on what shows it.
    Text,
    /// A password's value.
    Secret,
}

/// A list that was checked.
#[derive(Clone, Copy, Debug)]
pub struct Tree<'t>(&'t [u8]);

impl<'t> Tree<'t> {
    pub fn check(bytes: &'t [u8]) -> Result<Self, Error> {
        let (count, focus) = match bytes {
            [count, focus, 0, 0, ..] => (usize::from(*count), *focus),
            [_, _, _, _, ..] => return Err(Error::Field),
            _ => return Err(Error::Length),
        };
        let mut text = HEAD + count * PART;
        if count > PARTS || bytes.len() < text || bytes.len() > BYTES {
            return Err(Error::Length);
        }
        for n in 0..count {
            let part = &bytes[HEAD + n * PART..][..PART];
            let role = Role::of(part[0]).ok_or(Error::Field)?;
            if part[1] & !(CHECKED | DISABLED | SELECTED | LIVE) != 0 || part[5] != 0 {
                return Err(Error::Field);
            }
            if part[2] != NONE && usize::from(part[2]) >= n {
                return Err(Error::Order);
            }
            let (name, value) = (usize::from(part[3]), usize::from(part[4]));
            if role == Role::Password && value != 0 {
                return Err(Error::Secret);
            }
            let end = text + name + value;
            let own = bytes.get(text..end).ok_or(Error::Length)?;
            for piece in [&own[..name], &own[name..]] {
                if core::str::from_utf8(piece).map_err(|_| Error::Text)?.chars().any(acts) {
                    return Err(Error::Text);
                }
            }
            let cursor = usize::from(u16::from_le_bytes([part[14], part[15]]));
            // Both halves are text, checked above.
            if !core::str::from_utf8(&own[name..]).is_ok_and(|value| value.is_char_boundary(cursor)) {
                return Err(Error::Field);
            }
            text = end;
        }
        if text != bytes.len() {
            return Err(Error::Length);
        }
        let tree = Self(bytes);
        if focus != NONE && !tree.part(focus.into()).is_some_and(|part| part.state & DISABLED == 0) {
            return Err(Error::Order);
        }
        Ok(tree)
    }

    pub fn len(&self) -> usize {
        self.0[0].into()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The part the keyboard is on.
    pub fn focus(&self) -> Option<usize> {
        (self.0[1] != NONE).then_some(self.0[1].into())
    }

    pub fn part(&self, n: usize) -> Option<Part<'t>> {
        self.parts().nth(n)
    }

    pub fn parts(&self) -> impl Iterator<Item = Part<'t>> + use<'t> {
        let bytes = self.0;
        let count = usize::from(bytes[0]);
        let mut text = HEAD + count * PART;
        (0..count).map_while(move |n| {
            let part = bytes.get(HEAD + n * PART..)?.first_chunk::<PART>()?;
            let mut piece = |length: u8| {
                let from = text;
                text += usize::from(length);
                core::str::from_utf8(bytes.get(from..text)?).ok()
            };
            let two = |at: usize| u16::from_le_bytes([part[at], part[at + 1]]);
            Some(Part {
                role: Role::of(part[0])?,
                state: part[1],
                parent: (part[2] != NONE).then_some(part[2].into()),
                name: piece(part[3])?,
                value: piece(part[4])?,
                place: (two(6) as i16, two(8) as i16, two(10), two(12)),
                cursor: two(14).into(),
            })
        })
    }

    /// How deep in the window a part is.
    pub fn depth(&self, n: usize) -> usize {
        core::iter::successors(self.part(n), |part| self.part(part.parent?)).count().saturating_sub(1)
    }
}

/// The list a window sent last, in the desktop's own memory.
pub struct Kept {
    bytes: [u8; BYTES],
    len: usize,
    /// How many it sent.
    pub count: u64,
}

impl Default for Kept {
    fn default() -> Self {
        Self::new()
    }
}

impl Kept {
    pub const fn new() -> Self {
        Self { bytes: [0; BYTES], len: 0, count: 0 }
    }

    /// Take the place of what was there. Nothing changes if it is refused;
    /// an empty one takes back what was sent.
    pub fn set(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if !bytes.is_empty() {
            Tree::check(bytes)?;
        }
        self.bytes[..bytes.len()].copy_from_slice(bytes);
        (self.len, self.count) = (bytes.len(), self.count + 1);
        Ok(())
    }

    pub fn tree(&self) -> Option<Tree<'_>> {
        // It was checked when it came.
        (self.len > 0).then_some(Tree(&self.bytes[..self.len]))
    }
}

/// The SDK's side of it, to be read here.
#[cfg(test)]
#[path = "../../user/sdk/rust/access.rs"]
mod sdk;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_sdk_lists_is_what_is_read() {
        let mut access = sdk::Access::new();
        let group = access.add(sdk::Role::Group, "Sign in", "", (0, 0, 300, 200)).unwrap();
        for (n, (role, name, value)) in [(sdk::Role::Edit, "Ad", "Ayşe"), (sdk::Role::Password, "Parola", "çok gizli"), (sdk::Role::Check, "Beni hatırla", "")].into_iter().enumerate() {
            let part = access.add(role, name, value, (10, 20 * n as i32 - 5, 100, 18)).unwrap();
            access.inside(part, group);
        }
        access.cursor(1, 2).state(3, sdk::CHECKED);
        let tree = Tree::check(access.list(Some(2))).unwrap();
        let read: Vec<_> = tree.parts().collect();
        assert_eq!(tree.focus(), Some(2));
        assert_eq!(read[1], Part { role: Role::Edit, state: 0, parent: Some(0), name: "Ad", value: "Ayşe", place: (10, -5, 100, 18), cursor: 2 });
        assert_eq!((read[2].role, read[2].name, read[2].value), (Role::Password, "Parola", ""));
        assert_eq!((read[3].state, read[3].parent), (CHECKED, Some(0)));
        for (n, (role, _)) in ROLES.iter().enumerate() {
            assert_eq!(format!("{role:?}"), format!("{:?}", [
                sdk::Role::Group, sdk::Role::Label, sdk::Role::Button, sdk::Role::Edit, sdk::Role::Password, sdk::Role::Check,
                sdk::Role::List, sdk::Role::Item, sdk::Role::Menu, sdk::Role::Slider, sdk::Role::Heading, sdk::Role::Picture,
            ][n]));
        }
        assert_eq!([sdk::CHECKED, sdk::DISABLED, sdk::SELECTED, sdk::LIVE], [CHECKED, DISABLED, SELECTED, LIVE]);
    }

    type Own<'a> = (u8, u8, u8, &'a str, &'a str);

    fn list(focus: u8, parts: &[Own<'_>]) -> Vec<u8> {
        let mut out = vec![parts.len() as u8, focus, 0, 0];
        for (n, (role, state, parent, name, value)) in parts.iter().enumerate() {
            out.extend([*role, *state, *parent, name.len() as u8, value.len() as u8, 0]);
            for number in [n as u16 * 10, 0xfffe, 30, 40, value.len() as u16] {
                out.extend(number.to_le_bytes());
            }
        }
        parts.iter().for_each(|part| out.extend(part.3.bytes().chain(part.4.bytes())));
        out
    }

    #[test]
    fn a_window_is_read_back_as_it_was_sent() {
        let bytes = list(2, &[(1, 0, NONE, "Form", ""), (5, 0, 0, "Parola", ""), (4, LIVE, 0, "Ad", "Ayşe"), (6, CHECKED | DISABLED, 0, "", "")]);
        let tree = Tree::check(&bytes).unwrap();
        assert_eq!((tree.len(), tree.focus(), tree.is_empty()), (4, Some(2), false));
        let part = tree.part(2).unwrap();
        assert_eq!((part.role, part.name, part.value, part.parent, part.place, part.cursor), (Role::Edit, "Ad", "Ayşe", Some(0), (20, -2, 30, 40), 5));
        assert_eq!([0, 1, 2, 3].map(|n| tree.depth(n)), [0, 1, 1, 1]);
        assert_eq!(tree.part(4), None);
        assert_eq!(Role::of(12).unwrap().name(), "picture");
        for (n, (role, _)) in ROLES.iter().enumerate() {
            assert_eq!((*role as usize, Role::of(n as u8 + 1)), (n + 1, Some(*role)));
        }
    }

    #[test]
    fn what_is_wrong_is_refused_whole() {
        let good = list(0, &[(3, 0, NONE, "Seven", ""), (4, 0, NONE, "Sum", "1+2")]);
        assert!(Tree::check(&good).is_ok());
        let with = |at: usize, value: u8| {
            let mut bytes = good.clone();
            bytes[at] = value;
            Tree::check(&bytes).err()
        };
        assert_eq!(with(4, 5), None, "a password without a value");
        assert_eq!(with(4 + PART, 5), Some(Error::Secret));
        for (at, value, error) in [
            (0, 3, Error::Length), (0, 65, Error::Length), (1, 2, Error::Order), (2, 1, Error::Field),
            (4, 0, Error::Field), (4, 13, Error::Field), (5, 16, Error::Field), (5, DISABLED, Error::Order), (6, 0, Error::Order),
            (4 + PART + 2, 1, Error::Order), (7, 4, Error::Length), (9, 1, Error::Field), (18, 1, Error::Field),
            (36, 0x1b, Error::Text), (36, 0xff, Error::Text),
        ] {
            assert_eq!(with(at, value), Some(error), "{at}={value}");
        }
        assert!(with(0, 1).is_some() && with(0, 0).is_some());
        for len in 0..good.len() {
            assert!(Tree::check(&good[..len]).is_err(), "{len}");
        }
        assert_eq!(Tree::check(&[&good[..], b"x"].concat()).err(), Some(Error::Length));
        // A cursor in the middle of a letter.
        let mut half = list(0, &[(4, 0, NONE, "", "ş")]);
        half[4 + 14] = 1;
        assert_eq!(Tree::check(&half).err(), Some(Error::Field));
        let mut kept = Kept::new();
        kept.set(&good).unwrap();
        assert!(kept.set(&good[1..]).is_err());
        assert_eq!((kept.tree().unwrap().len(), kept.count), (2, 1));
        kept.set(b"").unwrap();
        assert!(kept.tree().is_none());
    }

    /// Whatever comes, it is refused or can be read to its end.
    #[test]
    fn nonsense_never_gets_through() {
        let full = list(1, &[(1, 0, NONE, "ağ", ""), (4, 0, 0, "x", "漢字"), (7, 4, 1, "", "y"), (8, 0, 2, "z", "")]);
        let mut seed = 0x1234_5678u32;
        let mut taken = 0;
        for _ in 0..200_000 {
            let mut bytes = full.clone();
            for _ in 0..1 + seed % 3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (seed >> 8) as usize % bytes.len();
                bytes[at] = (seed >> 24) as u8;
            }
            if let Ok(tree) = Tree::check(&bytes) {
                taken += 1;
                assert_eq!(tree.parts().count(), tree.len());
                for (n, part) in tree.parts().enumerate() {
                    assert!(tree.depth(n) <= n && part.value.is_char_boundary(part.cursor));
                    assert!(part.role != Role::Password || part.value.is_empty());
                }
            }
        }
        assert!(taken > 1000);
        let most: Vec<Own<'_>> = (0..PARTS).map(|n| (8, 0, if n == 0 { NONE } else { n as u8 - 1 }, "0123456789abcdef", "0123456789abcdef")).collect();
        let most = list(63, &most);
        assert_eq!((most.len(), Tree::check(&most).unwrap().depth(63)), (BYTES, 63));
    }
}
