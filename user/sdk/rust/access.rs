//! What a window is made of, told to the screen reader and the magnifier
//! (ADR-0460), and the keyboard's way through it.
//!
//! A program lists its parts each time they change and sends the list with
//! `Window::describe`; [`Focus`] goes from part to part with Tab, Shift+Tab
//! and the arrows, and says when Enter or Space presses one. The program
//! draws which part that is itself.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Role {
    Group = 1,
    Label,
    Button,
    Edit,
    /// A value given to it is not kept: secrets stay in the program.
    Password,
    Check,
    List,
    Item,
    Menu,
    Slider,
    Heading,
    Picture,
}

/// A part's state, bits.
pub const CHECKED: u8 = 1;
pub const DISABLED: u8 = 2;
pub const SELECTED: u8 = 4;
/// Its value is said when it changes, wherever the keyboard is.
pub const LIVE: u8 = 8;

const NONE: u8 = 0xff;
const PARTS: usize = 64;
const PART: usize = 16;
const TEXTS: usize = 4 + PARTS * PART;
const BYTES: usize = TEXTS + 2048;

/// Left, top, width and height, in the window's units.
pub type Place = (i32, i32, i32, i32);

/// The parts of a window.
pub struct Access {
    bytes: [u8; BYTES],
    count: usize,
    text: usize,
}

impl Default for Access {
    fn default() -> Self { Self::new() }
}

/// As much of the beginning of `text` as fits in `most` bytes.
fn beginning(text: &str, most: usize) -> &str {
    let end = (0..=most.min(text.len())).rfind(|&at| text.is_char_boundary(at)).unwrap_or(0);
    &text[..end]
}

impl Access {
    pub const fn new() -> Self { Self { bytes: [0; BYTES], count: 0, text: 0 } }

    /// Begin again, with nothing in the window.
    pub fn reset(&mut self) -> &mut Self {
        (self.count, self.text) = (0, 0);
        self
    }

    /// One more part, directly in the window, and its number; None if there
    /// is no room. What is longer than 255 bytes is cut.
    pub fn add(&mut self, role: Role, name: &str, value: &str, place: Place) -> Option<usize> {
        let value = if role == Role::Password { "" } else { beginning(value, 255) };
        let name = beginning(name, 255);
        let from = TEXTS + self.text;
        if self.count == PARTS || name.len() + value.len() > BYTES - from {
            return None;
        }
        let part = &mut self.bytes[4 + self.count * PART..][..PART];
        part[..6].copy_from_slice(&[role as u8, 0, NONE, name.len() as u8, value.len() as u8, 0]);
        let (x, y, w, h) = place;
        let near = |at: i32| (at.clamp(i16::MIN.into(), i16::MAX.into()) as i16).to_le_bytes();
        let long = |at: i32| (at.clamp(0, u16::MAX.into()) as u16).to_le_bytes();
        for (at, number) in [near(x), near(y), long(w), long(h), long(value.len() as i32)].iter().enumerate() {
            part[6 + 2 * at..][..2].copy_from_slice(number);
        }
        let middle = from + name.len();
        self.bytes[from..middle].copy_from_slice(name.as_bytes());
        self.bytes[middle..middle + value.len()].copy_from_slice(value.as_bytes());
        self.text += name.len() + value.len();
        self.count += 1;
        Some(self.count - 1)
    }

    fn part(&self, n: usize) -> Option<&[u8]> {
        (n < self.count).then(|| &self.bytes[4 + n * PART..][..PART])
    }

    fn part_mut(&mut self, n: usize) -> Option<&mut [u8]> {
        (n < self.count).then(|| &mut self.bytes[4 + n * PART..][..PART])
    }

    /// The state of part `n`: `CHECKED | LIVE` and so on.
    pub fn state(&mut self, n: usize, state: u8) -> &mut Self {
        if let Some(part) = self.part_mut(n) {
            part[1] = state & (CHECKED | DISABLED | SELECTED | LIVE);
        }
        self
    }

    /// Part `n` belongs to `parent`, a part added before it.
    pub fn inside(&mut self, n: usize, parent: usize) -> &mut Self {
        if parent < n && let Some(part) = self.part_mut(n) {
            part[2] = parent as u8;
        }
        self
    }

    /// Where in the value of part `n` the cursor is, in bytes; at its end
    /// until told.
    pub fn cursor(&mut self, n: usize, at: usize) -> &mut Self {
        if let Some(part) = self.part_mut(n) && at <= part[4].into() {
            part[14..].copy_from_slice(&(at as u16).to_le_bytes());
        }
        self
    }

    fn place(&self, n: usize) -> Option<Place> {
        let part = self.part(n)?;
        let two = |at: usize| [part[at], part[at + 1]];
        Some((i16::from_le_bytes(two(6)).into(), i16::from_le_bytes(two(8)).into(), u16::from_le_bytes(two(10)).into(), u16::from_le_bytes(two(12)).into()))
    }

    /// Whether the keyboard can be on part `n`: it can be used and is one of
    /// those that do something.
    pub fn takes_focus(&self, n: usize) -> bool {
        const DO: [u8; 6] = [Role::Button as u8, Role::Edit as u8, Role::Password as u8, Role::Check as u8, Role::Item as u8, Role::Slider as u8];
        self.part(n).is_some_and(|part| part[1] & DISABLED == 0 && DO.contains(&part[0]))
    }

    fn writes(&self, n: usize) -> bool {
        self.part(n).is_some_and(|part| [Role::Edit as u8, Role::Password as u8].contains(&part[0]))
    }

    /// The part at a place, the last one that covers it: what a click is on.
    pub fn at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.count).rfind(|&n| {
            self.takes_focus(n) && self.place(n).is_some_and(|(left, top, w, h)| (left..left + w).contains(&x) && (top..top + h).contains(&y))
        })
    }

    /// The list as the desktop reads it, the keyboard on part `focus`.
    pub fn list(&mut self, focus: Option<usize>) -> &[u8] {
        let end = 4 + self.count * PART;
        let focus = focus.filter(|&n| self.takes_focus(n)).map_or(NONE, |n| n as u8);
        self.bytes[..4].copy_from_slice(&[self.count as u8, focus, 0, 0]);
        // The texts follow the parts that there are; they are put back, so
        // that the list can be sent and gone on with.
        self.bytes[end..].rotate_left(TEXTS - end);
        &self.bytes[..end + self.text]
    }

    /// Undo what `list` moved.
    pub fn listed(&mut self) {
        let end = 4 + self.count * PART;
        self.bytes[end..].rotate_right(TEXTS - end);
    }
}

/// What a key did to the focus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Did {
    /// It is on another part.
    Moved,
    /// Enter or Space on this part.
    Pressed(usize),
    /// Nothing: the key is the program's.
    Nothing,
}

/// Which part the keyboard is on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Focus {
    pub on: usize,
    /// The shift keys held.
    shift: u8,
}

impl Focus {
    pub const fn new() -> Self { Self { on: 0, shift: 0 } }

    /// A key of the window, by its usage (`Event::code`). Tab and Shift+Tab
    /// go through the parts in their order and around; the arrows go to the
    /// nearest part that way, except in a field that is written in, where
    /// Left and Right are the text's.
    pub fn key(&mut self, usage: u16, down: bool, access: &Access) -> Did {
        let held = match usage { 0xe1 => 1, 0xe5 => 2, _ => 0 };
        if held != 0 {
            self.shift = if down { self.shift | held } else { self.shift & !held };
            return Did::Nothing;
        }
        if !down || access.count == 0 {
            return Did::Nothing;
        }
        let to = match usage {
            0x2b => {
                let step = if self.shift != 0 { access.count - 1 } else { 1 };
                let mut next = self.on % access.count;
                (0..access.count).find_map(|_| {
                    next = (next + step) % access.count;
                    access.takes_focus(next).then_some(next)
                })
            }
            0x4f | 0x50 if access.writes(self.on) => return Did::Nothing,
            0x4f => self.beside(access, 1, 0),
            0x50 => self.beside(access, -1, 0),
            0x51 => self.beside(access, 0, 1),
            0x52 => self.beside(access, 0, -1),
            0x28 | 0x58 | 0x2c if !access.writes(self.on) && access.takes_focus(self.on) => return Did::Pressed(self.on),
            _ => return Did::Nothing,
        };
        match to {
            Some(to) if to != self.on => {
                self.on = to;
                Did::Moved
            }
            _ => Did::Nothing,
        }
    }

    /// The nearest part in a direction; one straight ahead before others.
    fn beside(&self, access: &Access, dx: i32, dy: i32) -> Option<usize> {
        let middle = |(x, y, w, h): Place| (2 * x + w, 2 * y + h);
        let (x, y) = middle(access.place(self.on)?);
        (0..access.count).filter(|&n| n != self.on && access.takes_focus(n)).filter_map(|n| {
            let (tx, ty) = middle(access.place(n)?);
            let (ahead, aside) = ((tx - x) * dx + (ty - y) * dy, ((tx - x) * dy).abs() + ((ty - y) * dx).abs());
            (ahead > 0 && aside <= 4 * ahead).then_some((ahead + 3 * aside, n))
        }).min().map(|(_, n)| n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four by two buttons under a field, one of them not to be used.
    fn window() -> Access {
        let mut access = Access::new();
        access.add(Role::Edit, "Sum", "1+2", (0, 0, 200, 40));
        for n in 0..8 {
            access.add(Role::Button, ["a", "b", "c", "d", "e", "f", "g", "h"][n as usize], "", (n % 4 * 50, 50 + n / 4 * 50, 40, 40));
        }
        access.state(6, DISABLED);
        access
    }

    #[test]
    fn the_keyboard_goes_everywhere_and_back() {
        let access = window();
        let mut focus = Focus::new();
        let mut order = vec![];
        for _ in 0..8 {
            assert_eq!(focus.key(0x2b, true, &access), Did::Moved);
            assert_eq!(focus.key(0x2b, false, &access), Did::Nothing);
            order.push(focus.on);
        }
        assert_eq!(order, [1, 2, 3, 4, 5, 7, 8, 0]);
        focus.key(0xe5, true, &access);
        focus.key(0x2b, true, &access);
        assert_eq!(focus.on, 8);
        focus.key(0xe5, false, &access);
        focus.on = 1;
        for (key, on) in [(0x4f, 2), (0x51, 5), (0x4f, 7), (0x4f, 8), (0x4f, 8), (0x52, 4), (0x50, 3), (0x52, 0), (0x4f, 0), (0x51, 3)] {
            focus.key(key, true, &access);
            assert_eq!(focus.on, on, "{key:#x}");
        }
        assert_eq!(focus.key(0x28, true, &access), Did::Pressed(3));
        assert_eq!(focus.key(0x2c, true, &access), Did::Pressed(3));
        focus.on = 0;
        assert_eq!((focus.key(0x28, true, &access), focus.key(0x2c, true, &access)), (Did::Nothing, Did::Nothing));
        assert_eq!(Focus::new().key(0x2b, true, &Access::new()), Did::Nothing);
    }

    #[test]
    fn a_click_finds_its_part_and_a_password_stays() {
        let mut access = window();
        assert_eq!([access.at(55, 60), access.at(45, 60), access.at(60, 110), access.at(-1, 0)], [Some(2), None, None, None]);
        assert_eq!(access.add(Role::Password, "PIN", "1234", (0, 0, 1, 1)), Some(9));
        let list = access.list(Some(9)).to_vec();
        assert!(!list.windows(4).any(|four| four == b"1234"));
        assert_eq!((list[0], list[1], list.len()), (10, 9, 4 + 10 * 16 + 3 + 3 + 8 + 3));
        access.listed();
        assert_eq!(access.list(None)[2..], list[2..]);
    }

    #[test]
    fn each_part_says_what_it_belongs_to_and_whether_it_is_used() {
        use Role::*;
        let mut access = Access::new();
        let all = [Group, Label, Button, Edit, Password, Check, List, Item, Menu, Slider, Heading, Picture];
        for (n, role) in all.into_iter().enumerate() {
            assert_eq!(access.add(role, "", "ab", (n as i32, 0, 1, 1)), Some(n));
            access.inside(n, 0).cursor(n, 1).cursor(n, 3);
            assert_eq!(access.takes_focus(n), matches!(role, Button | Edit | Password | Check | Item | Slider), "{role:?}");
            let part = access.part(n).unwrap();
            assert_eq!((part[0], part[2], part[14]), (n as u8 + 1, if n == 0 { NONE } else { 0 }, if role == Password { 0 } else { 1 }));
        }
    }

    #[test]
    fn what_does_not_fit_is_left_out_whole() {
        let mut access = Access::new();
        let long = "ş".repeat(200);
        assert_eq!(access.add(Role::Label, "", &long, (0, 0, 1 << 20, -5)), Some(0));
        assert_eq!(access.list(Some(0))[..9], [1, 0xff, 0, 0, 2, 0, 0xff, 0, 254]);
        access.listed();
        let added = (0..PARTS).filter(|_| access.add(Role::Label, "", &long, (0, 0, 1, 1)).is_some()).count();
        assert_eq!(added, 7);
        assert_eq!((1..100).filter(|_| access.add(Role::Label, "", "", (0, 0, 1, 1)).is_some()).count(), PARTS - 8);
        assert_eq!(access.reset().list(None), [0, 0xff, 0, 0]);
    }
}
