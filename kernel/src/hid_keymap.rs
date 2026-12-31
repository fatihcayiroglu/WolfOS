//! Keyboard layouts (P5 WolfInput): turns USB HID keyboard usages (page 7,
//! the device-independent key codes the desktop routes) into the keys and
//! modifiers WolfTerminal encodes.
//!
//! - Layouts: US, Turkish Q and German (QWERTZ, DIN 2137). On Turkish Q
//!   and German, right Alt is AltGr.
//! - Shift, Caps Lock and Num Lock are tracked here. Caps Lock only changes
//!   letters, with Turkish casing on Turkish Q (i/İ, ı/I).
//! - With Ctrl held, letter keys keep their US letter, so Ctrl+C is Ctrl+C
//!   on every layout.
//! - On Turkish Q, Shift+3 (`^`) is a dead key: the next letter gets a
//!   circumflex (â ê î ô û, Â Ê Î Ô Û). Space or `^` again types the `^`;
//!   Backspace or Escape drops it; any other key types `^` and then
//!   itself, the second one coming from [`Keymap::pending`].
//! - On German, `^` (left of 1) is a dead circumflex, and the key left of
//!   Backspace a dead acute (á é í ó ú ý) or, with Shift, a dead grave
//!   (à è ì ò ù), in the same way, each typing its own sign when nothing
//!   composes.
//! - Other dead keys and AltGr symbols not listed in a table produce
//!   nothing yet.
//!
//! Pure: a key event in, at most one key out (plus at most one pending
//! key after a dead key), on press only.

#[cfg(test)]
#[path = "terminal_keys.rs"]
pub mod terminal_keys;
#[cfg(not(test))]
use crate::terminal_keys;

use terminal_keys::{Key, Mods};
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::key_layouts::{self, KeyLayout, SHEETS, Sheet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Only the desktop shell switches layouts; the keyboard smokes type
    /// Turkish Q.
    #[cfg(any(test, wolfos_desktop))]
    Us,
    TurkishQ,
    #[cfg(any(test, wolfos_desktop))]
    German,
    /// One of `wolfos_model::key_layouts::SHEETS`, by its place.
    #[cfg(any(test, wolfos_desktop))]
    Sheet(u8),
}

#[cfg(any(test, wolfos_desktop))]
impl From<KeyLayout> for Layout {
    fn from(layout: KeyLayout) -> Self {
        match layout {
            KeyLayout::TurkishQ => Self::TurkishQ,
            KeyLayout::Us => Self::Us,
            KeyLayout::German => Self::German,
            KeyLayout::Sheet(sheet) => Self::Sheet(sheet),
        }
    }
}

pub const CAPS_LOCK: u16 = 0x39;
pub const NUM_LOCK: u16 = 0x53;
pub const LEFT_CTRL: u16 = 0xe0;
pub const LEFT_SHIFT: u16 = 0xe1;
pub const LEFT_ALT: u16 = 0xe2;
pub const RIGHT_CTRL: u16 = 0xe4;
pub const RIGHT_SHIFT: u16 = 0xe5;
pub const RIGHT_ALT: u16 = 0xe6;

/// What one key types: plain, with Shift, with AltGr. `letter` keys follow
/// Caps Lock.
#[derive(Clone, Copy)]
struct Entry {
    base: char,
    shift: char,
    altgr: Option<char>,
    letter: bool,
}

const fn e(base: char, shift: char) -> Option<Entry> {
    Some(Entry {
        base,
        shift,
        altgr: None,
        letter: false,
    })
}

const fn g(base: char, shift: char, altgr: char) -> Option<Entry> {
    Some(Entry {
        base,
        shift,
        altgr: Some(altgr),
        letter: false,
    })
}

const fn l(base: char, shift: char) -> Option<Entry> {
    Some(Entry {
        base,
        shift,
        altgr: None,
        letter: true,
    })
}

const fn la(base: char, shift: char, altgr: char) -> Option<Entry> {
    Some(Entry {
        base,
        shift,
        altgr: Some(altgr),
        letter: true,
    })
}

/// Usages 0x04 (A) to 0x38 (/), then 0x64 (the ISO key left of Z).
const FIRST: u16 = 0x04;
const LAST: u16 = 0x38;
const ISO: u16 = 0x64;

const fn us_letter(usage: u16) -> char {
    (b'a' + (usage - FIRST) as u8) as char
}

fn us(usage: u16) -> Option<Entry> {
    match usage {
        0x04..=0x1d => {
            let c = us_letter(usage);
            l(c, c.to_ascii_uppercase())
        }
        0x1e => e('1', '!'),
        0x1f => e('2', '@'),
        0x20 => e('3', '#'),
        0x21 => e('4', '$'),
        0x22 => e('5', '%'),
        0x23 => e('6', '^'),
        0x24 => e('7', '&'),
        0x25 => e('8', '*'),
        0x26 => e('9', '('),
        0x27 => e('0', ')'),
        0x2c => e(' ', ' '),
        0x2d => e('-', '_'),
        0x2e => e('=', '+'),
        0x2f => e('[', '{'),
        0x30 => e(']', '}'),
        0x31 | 0x32 => e('\\', '|'),
        0x33 => e(';', ':'),
        0x34 => e('\'', '"'),
        0x35 => e('`', '~'),
        0x36 => e(',', '<'),
        0x37 => e('.', '>'),
        0x38 => e('/', '?'),
        ISO => e('<', '>'),
        _ => None,
    }
}

fn turkish_q(usage: u16) -> Option<Entry> {
    match usage {
        0x0c => l('ı', 'I'),
        0x14 => la('q', 'Q', '@'),
        0x08 => la('e', 'E', '€'),
        0x1e => g('1', '!', '>'),
        0x1f => g('2', '\'', '£'),
        0x20 => g('3', '^', '#'),
        0x21 => g('4', '+', '$'),
        0x22 => g('5', '%', '½'),
        0x23 => e('6', '&'),
        0x24 => g('7', '/', '{'),
        0x25 => g('8', '(', '['),
        0x26 => g('9', ')', ']'),
        0x27 => g('0', '=', '}'),
        0x2d => g('*', '?', '\\'),
        0x2e => g('-', '_', '|'),
        0x2f => l('ğ', 'Ğ'),
        0x30 => la('ü', 'Ü', '~'),
        0x31 | 0x32 => g(',', ';', '`'),
        0x33 => l('ş', 'Ş'),
        0x34 => l('i', 'İ'),
        0x35 => e('"', 'é'),
        0x36 => l('ö', 'Ö'),
        0x37 => l('ç', 'Ç'),
        0x38 => e('.', ':'),
        ISO => g('<', '>', '|'),
        _ => us(usage),
    }
}

/// German QWERTZ (DIN 2137 T1): Y and Z swapped, the umlauts and ß, and
/// AltGr's symbols. The dead keys (0x35 and 0x2e) are handled by `dead`;
/// with Shift, 0x35 types `°`.
#[cfg(any(test, wolfos_desktop))]
fn german(usage: u16) -> Option<Entry> {
    match usage {
        0x1c => l('z', 'Z'),
        0x1d => l('y', 'Y'),
        0x14 => la('q', 'Q', '@'),
        0x08 => la('e', 'E', '€'),
        0x10 => la('m', 'M', 'µ'),
        0x1e => e('1', '!'),
        0x1f => g('2', '"', '²'),
        0x20 => g('3', '§', '³'),
        0x21 => e('4', '$'),
        0x22 => e('5', '%'),
        0x23 => e('6', '&'),
        0x24 => g('7', '/', '{'),
        0x25 => g('8', '(', '['),
        0x26 => g('9', ')', ']'),
        0x27 => g('0', '=', '}'),
        0x2d => g('ß', '?', '\\'),
        0x2e => e('´', '`'),
        0x2f => l('ü', 'Ü'),
        0x30 => g('+', '*', '~'),
        0x31 | 0x32 => e('#', '\''),
        0x33 => l('ö', 'Ö'),
        0x34 => l('ä', 'Ä'),
        0x35 => e('^', '°'),
        0x36 => e(',', ';'),
        0x37 => e('.', ':'),
        0x38 => e('-', '_'),
        ISO => g('<', '>', '|'),
        _ => us(usage),
    }
}

fn special(usage: u16) -> Option<Key> {
    Some(match usage {
        0x28 | 0x58 => Key::Enter,
        0x29 => Key::Escape,
        0x2a => Key::Backspace,
        0x2b => Key::Tab,
        0x3a..=0x45 => Key::F((usage - 0x3a + 1) as u8),
        0x49 => Key::Insert,
        0x4a => Key::Home,
        0x4b => Key::PageUp,
        0x4c => Key::Delete,
        0x4d => Key::End,
        0x4e => Key::PageDown,
        0x4f => Key::Right,
        0x50 => Key::Left,
        0x51 => Key::Down,
        0x52 => Key::Up,
        _ => return None,
    })
}

/// Keypad keys 1-9, 0 and the decimal point, with Num Lock on and off.
fn keypad(usage: u16, num_lock: bool) -> Option<Key> {
    const DIGITS: [char; 10] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'];
    const MOVES: [Option<Key>; 10] = [
        Some(Key::End),
        Some(Key::Down),
        Some(Key::PageDown),
        Some(Key::Left),
        None,
        Some(Key::Right),
        Some(Key::Home),
        Some(Key::Up),
        Some(Key::PageUp),
        Some(Key::Insert),
    ];
    match usage {
        0x54 => Some(Key::Char('/')),
        0x55 => Some(Key::Char('*')),
        0x56 => Some(Key::Char('-')),
        0x57 => Some(Key::Char('+')),
        0x59..=0x62 => {
            let i = usize::from(usage - 0x59);
            if num_lock {
                Some(Key::Char(DIGITS[i]))
            } else {
                MOVES[i]
            }
        }
        0x63 if num_lock => Some(Key::Char('.')),
        0x63 => Some(Key::Delete),
        _ => None,
    }
}

/// Turkish casing for Caps Lock without Shift and Shift with Caps Lock.
fn caps(entry: Entry, shifted: bool) -> char {
    if shifted { entry.shift } else { entry.base }
}

#[derive(Clone)]
pub struct Keymap {
    layout: Layout,
    /// Held modifier keys, one bit per usage 0xE0 + n.
    held: u8,
    caps_lock: bool,
    num_lock: bool,
    /// A dead key waits for the next key.
    dead: Option<Accent>,
    /// A key that still has to be sent after the one `key` returned.
    pending: Option<(Key, Mods)>,
}

/// Turkish Q's dead circumflex: Shift+3.
const DEAD_CIRCUMFLEX: u16 = 0x20;
/// German's dead keys: `^` left of 1, and acute/grave left of Backspace.
#[cfg(any(test, wolfos_desktop))]
const GERMAN_CIRCUMFLEX: u16 = 0x35;
#[cfg(any(test, wolfos_desktop))]
const GERMAN_ACUTE: u16 = 0x2e;
const SPACE: u16 = 0x2c;
const BACKSPACE: u16 = 0x2a;
const ESCAPE: u16 = 0x29;

/// What a dead key puts on the next letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Circumflex,
    /// Only German types acute and grave.
    #[cfg(any(test, wolfos_desktop))]
    Acute,
    #[cfg(any(test, wolfos_desktop))]
    Grave,
    /// A sheet's dead key, by the combining mark it adds.
    #[cfg(any(test, wolfos_desktop))]
    Mark(char),
}

impl Accent {
    /// The sign typed when nothing composes.
    const fn sign(self) -> char {
        match self {
            Self::Circumflex => '^',
            #[cfg(any(test, wolfos_desktop))]
            Self::Acute => '´',
            #[cfg(any(test, wolfos_desktop))]
            Self::Grave => '`',
            #[cfg(any(test, wolfos_desktop))]
            Self::Mark(mark) => key_layouts::sign(mark),
        }
    }

    /// The letter with this accent, where Latin-1 or Latin-5 has one.
    fn compose(self, c: char) -> Option<char> {
        match self {
            Self::Circumflex => circumflex(c),
            #[cfg(any(test, wolfos_desktop))]
            Self::Acute => acute(c),
            #[cfg(any(test, wolfos_desktop))]
            Self::Grave => grave(c),
            #[cfg(any(test, wolfos_desktop))]
            Self::Mark(mark) => key_layouts::accented(c, mark),
        }
    }
}

fn circumflex(c: char) -> Option<char> {
    Some(match c {
        'a' => 'â',
        'e' => 'ê',
        'i' => 'î',
        'o' => 'ô',
        'u' => 'û',
        'A' => 'Â',
        'E' => 'Ê',
        'I' | 'İ' => 'Î',
        'O' => 'Ô',
        'U' => 'Û',
        _ => return None,
    })
}

#[cfg(any(test, wolfos_desktop))]
fn acute(c: char) -> Option<char> {
    Some(match c {
        'a' => 'á',
        'e' => 'é',
        'i' => 'í',
        'o' => 'ó',
        'u' => 'ú',
        'y' => 'ý',
        'A' => 'Á',
        'E' => 'É',
        'I' => 'Í',
        'O' => 'Ó',
        'U' => 'Ú',
        'Y' => 'Ý',
        _ => return None,
    })
}

#[cfg(any(test, wolfos_desktop))]
fn grave(c: char) -> Option<char> {
    Some(match c {
        'a' => 'à',
        'e' => 'è',
        'i' => 'ì',
        'o' => 'ò',
        'u' => 'ù',
        'A' => 'À',
        'E' => 'È',
        'I' => 'Ì',
        'O' => 'Ò',
        'U' => 'Ù',
        _ => return None,
    })
}

impl Keymap {
    pub const fn new(layout: Layout) -> Self {
        Self {
            layout,
            held: 0,
            caps_lock: false,
            num_lock: true,
            dead: None,
            pending: None,
        }
    }

    /// The key still owed after the last [`Keymap::key`], if any. Callers
    /// send it right after that key.
    pub fn pending(&mut self) -> Option<(Key, Mods)> {
        self.pending.take()
    }

    /// Whether a dead key is waiting for the next key.
    #[cfg(test)]
    pub fn dead_key(&self) -> bool {
        self.dead.is_some()
    }

    #[cfg(test)]
    pub fn layout(&self) -> Layout {
        self.layout
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.dead = None;
        self.pending = None;
    }

    /// Caps Lock is one for all windows, each of which has its own map.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_caps_lock(&mut self, on: bool) {
        self.caps_lock = on;
    }

    /// What a key shows on a keyboard with this layout: what it types with
    /// Shift, AltGr and Caps Lock as they are, a dead key's sign.
    #[cfg(any(test, wolfos_desktop))]
    pub fn label(layout: Layout, usage: u16, (shift, altgr, caps_lock): (bool, bool, bool)) -> [Option<char>; 2] {
        let held = u8::from(shift) << (LEFT_SHIFT - LEFT_CTRL) | u8::from(altgr) << (RIGHT_ALT - LEFT_CTRL);
        let mut map = Self { held, caps_lock, ..Self::new(layout) };
        if let Some(accent) = map.dead_key_at(usage, map.mods()) {
            return [Some(accent.sign()), None];
        }
        let typed = |key: Option<(Key, Mods)>| match key {
            Some((Key::Char(ch), _)) => Some(ch),
            _ => None,
        };
        let first = map.plain_key(usage, true);
        [typed(first), typed(map.pending())]
    }

    #[cfg(test)]
    pub fn caps_lock(&self) -> bool {
        self.caps_lock
    }

    #[cfg(test)]
    pub fn num_lock(&self) -> bool {
        self.num_lock
    }

    fn holds(&self, usage: u16) -> bool {
        self.held & (1 << (usage - LEFT_CTRL)) != 0
    }

    /// The modifiers held, as USB has them: a bit for each, from the left Ctrl on.
    #[cfg(any(test, wolfos_desktop))]
    pub fn held(&self) -> u8 {
        self.held
    }

    fn altgr(&self) -> bool {
        let has_altgr = match self.layout {
            Layout::TurkishQ => true,
            #[cfg(any(test, wolfos_desktop))]
            Layout::German => true,
            #[cfg(any(test, wolfos_desktop))]
            Layout::Us => false,
            #[cfg(any(test, wolfos_desktop))]
            Layout::Sheet(_) => true,
        };
        has_altgr && self.holds(RIGHT_ALT)
    }

    /// The modifiers a key is sent with. AltGr is not Alt.
    pub fn mods(&self) -> Mods {
        Mods {
            shift: self.holds(LEFT_SHIFT) || self.holds(RIGHT_SHIFT),
            alt: self.holds(LEFT_ALT) || (self.holds(RIGHT_ALT) && !self.altgr()),
            ctrl: self.holds(LEFT_CTRL) || self.holds(RIGHT_CTRL),
        }
    }

    fn entry(&self, usage: u16) -> Option<Entry> {
        match self.layout {
            #[cfg(any(test, wolfos_desktop))]
            Layout::Us => us(usage),
            Layout::TurkishQ => turkish_q(usage),
            #[cfg(any(test, wolfos_desktop))]
            Layout::German => german(usage),
            #[cfg(any(test, wolfos_desktop))]
            Layout::Sheet(_) => None,
        }
    }

    #[cfg(any(test, wolfos_desktop))]
    fn sheet(&self) -> Option<&'static Sheet> {
        match self.layout {
            Layout::Sheet(sheet) => SHEETS.get(usize::from(sheet)),
            _ => None,
        }
    }

    /// A key went down or up. Returns the key to send, on presses only.
    /// After a dead key a second key may be owed: see [`Keymap::pending`].
    pub fn key(&mut self, usage: u16, down: bool) -> Option<(Key, Mods)> {
        self.pending = None;
        let is_modifier = (LEFT_CTRL..=0xe7).contains(&usage);
        if !down || is_modifier || usage == CAPS_LOCK || usage == NUM_LOCK {
            return self.plain_key(usage, down);
        }
        let mods = self.mods();
        let starts_dead = self.dead_key_at(usage, mods);
        let Some(waiting) = self.dead else {
            if let Some(accent) = starts_dead {
                self.dead = Some(accent);
                return None;
            }
            return self.plain_key(usage, down);
        };
        self.dead = None;
        let sign = (
            Key::Char(waiting.sign()),
            Mods {
                shift: false,
                alt: false,
                ctrl: false,
            },
        );
        match usage {
            BACKSPACE | ESCAPE => return None,
            SPACE if !mods.ctrl && !mods.alt => return Some(sign),
            _ => {}
        }
        if let Some(accent) = starts_dead {
            // A second dead key: both signs, the second one owed.
            self.pending = Some((Key::Char(accent.sign()), sign.1));
            return Some(sign);
        }
        let key = self.plain_key(usage, down);
        if let Some((Key::Char(c), mods)) = key {
            if !mods.ctrl && !mods.alt {
                if let Some(composed) = waiting.compose(c) {
                    return Some((Key::Char(composed), mods));
                }
            }
        }
        // Not a letter that takes this accent: the sign comes first.
        self.pending = key;
        Some(sign)
    }

    /// The accent a key starts as a dead key on this layout, with these
    /// modifiers: never with Ctrl or AltGr.
    fn dead_key_at(&self, usage: u16, mods: Mods) -> Option<Accent> {
        #[cfg(any(test, wolfos_desktop))]
        if let Some(sheet) = self.sheet() {
            let ch = sheet.types(usage, mods.shift, self.altgr(), self.caps_lock)?;
            return key_layouts::dead(ch).filter(|_| !mods.ctrl).map(Accent::Mark);
        }
        if mods.ctrl || self.altgr() {
            return None;
        }
        match (self.layout, usage, mods.shift) {
            (Layout::TurkishQ, DEAD_CIRCUMFLEX, true) => Some(Accent::Circumflex),
            #[cfg(any(test, wolfos_desktop))]
            (Layout::German, GERMAN_CIRCUMFLEX, false) => Some(Accent::Circumflex),
            #[cfg(any(test, wolfos_desktop))]
            (Layout::German, GERMAN_ACUTE, false) => Some(Accent::Acute),
            #[cfg(any(test, wolfos_desktop))]
            (Layout::German, GERMAN_ACUTE, true) => Some(Accent::Grave),
            _ => None,
        }
    }

    /// `key` without dead keys.
    fn plain_key(&mut self, usage: u16, down: bool) -> Option<(Key, Mods)> {
        if (LEFT_CTRL..=0xe7).contains(&usage) {
            let bit = 1 << (usage - LEFT_CTRL);
            if down {
                self.held |= bit;
            } else {
                self.held &= !bit;
            }
            return None;
        }
        if !down {
            return None;
        }
        match usage {
            CAPS_LOCK => {
                self.caps_lock = !self.caps_lock;
                return None;
            }
            NUM_LOCK => {
                self.num_lock = !self.num_lock;
                return None;
            }
            _ => {}
        }
        let mods = self.mods();
        if let Some(key) = special(usage).or_else(|| keypad(usage, self.num_lock)) {
            return Some((key, mods));
        }
        #[cfg(any(test, wolfos_desktop))]
        if let Some(sheet) = self.sheet() {
            return self.sheet_key(sheet, usage, mods);
        }
        if !((FIRST..=LAST).contains(&usage) || usage == ISO) {
            return None;
        }
        let entry = self.entry(usage)?;
        if self.altgr() {
            // AltGr types its own symbol, without Alt or Shift.
            let mods = Mods {
                shift: false,
                alt: false,
                ..mods
            };
            return entry.altgr.map(|c| (Key::Char(c), mods));
        }
        if mods.ctrl && (FIRST..=0x1d).contains(&usage) {
            return Some((Key::Char(us_letter(usage)), mods));
        }
        let shifted = mods.shift != (entry.letter && self.caps_lock);
        Some((Key::Char(caps(entry, shifted)), mods))
    }

    #[cfg(any(test, wolfos_desktop))]
    fn sheet_key(&mut self, sheet: &Sheet, usage: u16, mods: Mods) -> Option<(Key, Mods)> {
        if usage == SPACE {
            return Some((Key::Char(' '), mods));
        }
        if mods.ctrl && !self.altgr() && (FIRST..=0x1d).contains(&usage) {
            return Some((Key::Char(us_letter(usage)), mods));
        }
        let altgr = self.altgr();
        let ch = sheet.types(usage, mods.shift, altgr, self.caps_lock)?;
        let mods = if altgr { Mods { shift: false, alt: false, ..mods } } else { mods };
        if let Some((first, second)) = key_layouts::pair(ch) {
            self.pending = Some((Key::Char(second), mods));
            return Some((Key::Char(first), mods));
        }
        Some((Key::Char(ch), mods))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_label_is_what_the_key_types() {
        let show = |layout, usage, held| Keymap::label(layout, usage, held)[0];
        let (none, shift, altgr, caps) = ((false, false, false), (true, false, false), (false, true, false), (false, false, true));
        assert_eq!([none, shift, altgr, caps].map(|held| show(Layout::TurkishQ, 0x0c, held)), [Some('ı'), Some('I'), None, Some('I')]);
        assert_eq!([none, shift, altgr].map(|held| show(Layout::TurkishQ, 0x14, held)), [Some('q'), Some('Q'), Some('@')]);
        // Dead keys show their sign, and keys that type nothing show none.
        assert_eq!((show(Layout::TurkishQ, 0x20, shift), show(Layout::German, 0x2e, none)), (Some('^'), Some('´')));
        assert_eq!((show(Layout::Us, 0x64, none), show(Layout::Us, 0x28, none), show(Layout::Us, 0xe1, none)), (Some('<'), None, None));
        // Every layout: the same as the key pressed.
        for sheet in 0..SHEETS.len() as u8 {
            for usage in FIRST..=LAST {
                let mut map = Keymap::new(Layout::Sheet(sheet));
                if let Some((Key::Char(ch), _)) = map.key(usage, true) {
                    assert_eq!(Keymap::label(Layout::Sheet(sheet), usage, none), [Some(ch), map.pending().and_then(|(key, _)| if let Key::Char(ch) = key { Some(ch) } else { None })]);
                }
            }
        }
    }

    use super::terminal_keys::encode;
    use super::*;

    /// Press and release one key (Shift held if asked), collecting the
    /// key and any pending one as text; other keys show as `<..>`.
    fn press(map: &mut Keymap, usage: u16, shift: bool) -> String {
        if shift {
            map.key(LEFT_SHIFT, true);
        }
        let mut out = String::new();
        let first = map.key(usage, true);
        for key in [first, map.pending()].into_iter().flatten() {
            match key.0 {
                Key::Char(c) => out.push(c),
                other => out.push_str(&format!("<{other:?}>")),
            }
        }
        map.key(usage, false);
        if shift {
            map.key(LEFT_SHIFT, false);
        }
        out
    }

    const TR_I: u16 = 0x34;
    const O: u16 = 0x12;
    const U: u16 = 0x18;
    const B: u16 = 0x05;
    const DOTLESS_I: u16 = 0x0c;

    #[test]
    fn dead_circumflex_composes_turkish_vowels() {
        let mut map = Keymap::new(Layout::TurkishQ);
        let mut text = String::new();
        for (usage, shift) in [
            (A, false),
            (E, false),
            (TR_I, false),
            (O, false),
            (U, false),
            (A, true),
            (E, true),
            (TR_I, true),
            (O, true),
            (U, true),
        ] {
            assert_eq!(press(&mut map, DEAD_CIRCUMFLEX, true), "");
            assert!(map.dead_key());
            text.push_str(&press(&mut map, usage, shift));
            assert!(!map.dead_key());
        }
        assert_eq!(text, "âêîôûÂÊÎÔÛ");
        // Caps Lock capitalises the composed letter too, with Turkish İ.
        map.key(CAPS_LOCK, true);
        map.key(CAPS_LOCK, false);
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, TR_I, false), "Î");
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, A, false), "Â");
        // A plain key after the composition is plain again.
        assert_eq!(press(&mut map, A, false), "A");
    }

    #[test]
    fn dead_circumflex_without_a_vowel() {
        let mut map = Keymap::new(Layout::TurkishQ);
        // Space types the hat alone.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, 0x2c, false), "^");
        // Twice types two hats, and nothing stays dead.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, DEAD_CIRCUMFLEX, true), "^^");
        assert!(!map.dead_key());
        assert_eq!(press(&mut map, A, false), "a");
        // A letter without a circumflex: the hat, then the letter.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, B, false), "^b");
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, DOTLESS_I, false), "^ı");
        // Digits and other keys too.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, 0x1e, false), "^1");
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(press(&mut map, 0x28, false), "^<Enter>");
        // Backspace and Escape drop the hat.
        for cancel in [0x2a, 0x29] {
            press(&mut map, DEAD_CIRCUMFLEX, true);
            assert_eq!(press(&mut map, cancel, false), "");
            assert!(!map.dead_key());
            assert_eq!(press(&mut map, A, false), "a");
        }
        // Modifiers and lock keys don't use the dead key up.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        map.key(LEFT_SHIFT, true);
        map.key(LEFT_SHIFT, false);
        map.key(NUM_LOCK, true);
        map.key(NUM_LOCK, false);
        map.key(NUM_LOCK, true);
        map.key(NUM_LOCK, false);
        assert_eq!(press(&mut map, U, false), "û");
        // Ctrl keeps its letter: hat first, then Ctrl+A unchanged.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        map.key(LEFT_CTRL, true);
        assert_eq!(map.key(A, true), Some((Key::Char('^'), Mods::default())));
        let (key, mods) = map.pending().unwrap();
        assert_eq!(key, Key::Char('a'));
        assert!(mods.ctrl);
        map.key(A, false);
        map.key(LEFT_CTRL, false);
        // A pending key not taken is gone after the next key.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        assert_eq!(map.key(B, true), Some((Key::Char('^'), Mods::default())));
        map.key(B, false);
        assert_eq!(map.key(A, true), Some((Key::Char('a'), Mods::default())));
        assert_eq!(map.pending(), None);
        map.key(A, false);
        // Changing layout drops a waiting hat.
        press(&mut map, DEAD_CIRCUMFLEX, true);
        map.set_layout(Layout::TurkishQ);
        assert!(!map.dead_key());
        assert_eq!(press(&mut map, A, false), "a");
    }

    #[test]
    fn only_turkish_shift_3_is_dead() {
        // US Shift+6 is a plain ^, and US Shift+3 is #.
        let mut us = Keymap::new(Layout::Us);
        assert_eq!(press(&mut us, 0x23, true), "^");
        assert_eq!(press(&mut us, DEAD_CIRCUMFLEX, true), "#");
        assert!(!us.dead_key());
        assert_eq!(press(&mut us, A, false), "a");
        // Turkish 3 without Shift and AltGr+3 are not dead.
        let mut map = Keymap::new(Layout::TurkishQ);
        assert_eq!(press(&mut map, DEAD_CIRCUMFLEX, false), "3");
        map.key(RIGHT_ALT, true);
        assert_eq!(press(&mut map, DEAD_CIRCUMFLEX, false), "#");
        map.key(RIGHT_ALT, false);
        assert!(!map.dead_key());
        // Ctrl+Shift+3 is not dead either.
        map.key(LEFT_CTRL, true);
        press(&mut map, DEAD_CIRCUMFLEX, true);
        map.key(LEFT_CTRL, false);
        assert!(!map.dead_key());
        // Nothing is ever left pending without a dead key.
        for usage in 0x04..=0x38 {
            map.key(usage, true);
            assert_eq!(map.pending(), None, "{usage:#x}");
            map.key(usage, false);
        }
    }

    /// Press and release each usage, holding Shift where the flag says so.
    fn typed(map: &mut Keymap, keys: &[(u16, bool)]) -> String {
        let mut out = String::new();
        for &(usage, shift) in keys {
            if shift {
                map.key(LEFT_SHIFT, true);
            }
            // Shift+3 on Turkish Q is a dead `^`: the next key sends it,
            // followed by that key's own character from `pending`.
            let first = map.key(usage, true);
            for key in [first, map.pending()].into_iter().flatten() {
                if let (Key::Char(c), _) = key {
                    out.push(c);
                }
            }
            map.key(usage, false);
            if shift {
                map.key(LEFT_SHIFT, false);
            }
        }
        out
    }

    const fn k(usage: u16) -> (u16, bool) {
        (usage, false)
    }

    const fn s(usage: u16) -> (u16, bool) {
        (usage, true)
    }

    // Usages by US key cap.
    const A: u16 = 0x04;
    const C: u16 = 0x06;
    const E: u16 = 0x08;
    const I: u16 = 0x0c;
    const Q: u16 = 0x14;
    const LBRACKET: u16 = 0x2f;
    const RBRACKET: u16 = 0x30;
    const SEMICOLON: u16 = 0x33;
    const QUOTE: u16 = 0x34;
    const COMMA: u16 = 0x36;
    const PERIOD: u16 = 0x37;
    const SLASH: u16 = 0x38;

    #[test]
    fn us_layout_types_ascii() {
        let mut map = Keymap::new(Layout::Us);
        let all: Vec<(u16, bool)> = (0x04..=0x38)
            .filter(|u| !(0x28..=0x2b).contains(u))
            .flat_map(|u| [k(u), s(u)])
            .collect();
        let text = typed(&mut map, &all);
        assert_eq!(
            text,
            "aAbBcCdDeEfFgGhHiIjJkKlLmMnNoOpPqQrRsStTuUvVwWxXyYzZ\
             1!2@3#4$5%6^7&8*9(0)  -_=+[{]}\\|\\|;:'\"`~,<.>/?"
        );
        assert_eq!(typed(&mut map, &[k(ISO), s(ISO)]), "<>");
    }

    #[test]
    fn turkish_q_types_turkish_letters_and_symbols() {
        let mut map = Keymap::new(Layout::TurkishQ);
        // "Işık ağırlığı" and "İçöü." typed on a Turkish Q keyboard.
        let words = [
            s(I),
            k(SEMICOLON),
            k(I),
            k(0x0e),
            k(0x2c),
            k(A),
            k(LBRACKET),
            k(I),
            k(0x15),
            k(0x0f),
            k(I),
            k(LBRACKET),
            k(I),
        ];
        assert_eq!(typed(&mut map, &words), "Işık ağırlığı");
        let letters = [s(QUOTE), k(PERIOD), k(COMMA), k(RBRACKET), k(SLASH)];
        assert_eq!(typed(&mut map, &letters), "İçöü.");
        let symbols = [
            s(0x1f),
            s(0x20),
            s(0x21),
            s(0x24),
            s(0x27),
            k(0x2d),
            s(0x2d),
            k(0x2e),
            s(0x38),
            s(0x35),
            k(0x35),
            k(0x31),
            s(0x31),
        ];
        assert_eq!(typed(&mut map, &symbols), "'^+/=*?-:é\",;");
    }

    #[test]
    fn caps_lock_follows_turkish_casing() {
        let mut map = Keymap::new(Layout::TurkishQ);
        map.key(CAPS_LOCK, true);
        map.key(CAPS_LOCK, false);
        assert!(map.caps_lock());
        // i and ı keys capitalise to İ and I; Shift undoes Caps Lock.
        assert_eq!(typed(&mut map, &[k(QUOTE), k(I), s(QUOTE), s(I)]), "İIiı");
        // Caps Lock leaves digits and symbols alone.
        assert_eq!(
            typed(&mut map, &[k(0x1e), k(0x2d), k(PERIOD), k(LBRACKET)]),
            "1*ÇĞ"
        );
        map.key(CAPS_LOCK, true);
        assert!(!map.caps_lock());
        assert_eq!(typed(&mut map, &[k(QUOTE), k(I)]), "iı");
        // On US, Caps Lock gives the ASCII capital.
        let mut us = Keymap::new(Layout::Us);
        us.key(CAPS_LOCK, true);
        assert_eq!(typed(&mut us, &[k(I), s(I), k(0x1e)]), "Ii1");
        // Another window's map is told, and its key then turns it back.
        let mut other = Keymap::new(Layout::Us);
        other.set_caps_lock(true);
        assert_eq!(typed(&mut other, &[k(I)]), "I");
        other.key(CAPS_LOCK, true);
        assert_eq!(typed(&mut other, &[k(I)]), "i");
    }

    #[test]
    fn altgr_on_turkish_q_and_alt_elsewhere() {
        let mut map = Keymap::new(Layout::TurkishQ);
        map.key(RIGHT_ALT, true);
        let all = [
            k(Q),
            k(E),
            k(0x24),
            k(0x25),
            k(0x26),
            k(0x27),
            k(0x2d),
            k(0x2e),
            k(RBRACKET),
            k(0x31),
            k(ISO),
            k(0x1e),
            k(0x1f),
            k(0x20),
            k(0x21),
            k(0x22),
        ];
        assert_eq!(typed(&mut map, &all), "@€{[]}\\|~`|>£#$½");
        // AltGr is neither Alt nor Shift, even with Shift held.
        map.key(LEFT_SHIFT, true);
        assert_eq!(map.key(Q, true), Some((Key::Char('@'), Mods::default())));
        map.key(LEFT_SHIFT, false);
        // Other keys under AltGr carry no Alt either.
        assert!(!map.mods().alt);
        assert_eq!(map.key(0x52, true), Some((Key::Up, Mods::default())));
        // A key with no AltGr symbol types nothing.
        assert_eq!(map.key(A, true), None);
        assert_eq!(map.key(LBRACKET, true), None);
        map.key(RIGHT_ALT, false);
        // On US, right Alt is Alt.
        let mut us = Keymap::new(Layout::Us);
        us.key(RIGHT_ALT, true);
        let (key, mods) = us.key(Q, true).unwrap();
        assert_eq!(key, Key::Char('q'));
        assert!(mods.alt);
        assert_eq!(encode(key, mods, false).as_bytes(), b"\x1bq");
        // Left Alt is Alt on Turkish Q too.
        map.key(LEFT_ALT, true);
        let (key, mods) = map.key(I, true).unwrap();
        assert_eq!(encode(key, mods, false).as_bytes(), "\x1bı".as_bytes());
    }

    #[test]
    fn ctrl_keeps_us_letters() {
        for layout in [Layout::Us, Layout::TurkishQ] {
            let mut map = Keymap::new(layout);
            map.key(RIGHT_CTRL, true);
            let (key, mods) = map.key(C, true).unwrap();
            assert_eq!(encode(key, mods, false).as_bytes(), [0x03]);
            // The key that types ı on Turkish Q is still Ctrl+I (Tab code).
            let (key, mods) = map.key(I, true).unwrap();
            assert_eq!(encode(key, mods, false).as_bytes(), [0x09]);
            map.key(RIGHT_CTRL, false);
            assert_eq!(map.mods(), Mods::default());
        }
    }

    #[test]
    fn special_and_keypad_keys() {
        let mut map = Keymap::new(Layout::TurkishQ);
        let expect = [
            (0x28, Key::Enter),
            (0x58, Key::Enter),
            (0x29, Key::Escape),
            (0x2a, Key::Backspace),
            (0x2b, Key::Tab),
            (0x3a, Key::F(1)),
            (0x45, Key::F(12)),
            (0x49, Key::Insert),
            (0x4a, Key::Home),
            (0x4b, Key::PageUp),
            (0x4c, Key::Delete),
            (0x4d, Key::End),
            (0x4e, Key::PageDown),
            (0x4f, Key::Right),
            (0x50, Key::Left),
            (0x51, Key::Down),
            (0x52, Key::Up),
            (0x54, Key::Char('/')),
            (0x55, Key::Char('*')),
            (0x56, Key::Char('-')),
            (0x57, Key::Char('+')),
            (0x59, Key::Char('1')),
            (0x61, Key::Char('9')),
            (0x62, Key::Char('0')),
            (0x63, Key::Char('.')),
        ];
        for (usage, key) in expect {
            assert_eq!(
                map.key(usage, true),
                Some((key, Mods::default())),
                "{usage:#x}"
            );
            assert_eq!(map.key(usage, false), None);
        }
        map.key(NUM_LOCK, true);
        assert!(!map.num_lock());
        let moves = [
            (0x59, Some(Key::End)),
            (0x5a, Some(Key::Down)),
            (0x5b, Some(Key::PageDown)),
            (0x5c, Some(Key::Left)),
            (0x5d, None),
            (0x5e, Some(Key::Right)),
            (0x5f, Some(Key::Home)),
            (0x60, Some(Key::Up)),
            (0x61, Some(Key::PageUp)),
            (0x62, Some(Key::Insert)),
            (0x63, Some(Key::Delete)),
        ];
        for (usage, key) in moves {
            assert_eq!(map.key(usage, true).map(|(k, _)| k), key, "{usage:#x}");
        }
        // Shift+Tab and Shift+Up keep Shift for the terminal.
        map.key(LEFT_SHIFT, true);
        let (key, mods) = map.key(0x2b, true).unwrap();
        assert_eq!(encode(key, mods, false).as_bytes(), b"\x1b[Z");
        let (key, mods) = map.key(0x52, true).unwrap();
        assert_eq!(encode(key, mods, false).as_bytes(), b"\x1b[1;2A");
        // Keys with no meaning here, and releases, give nothing.
        for usage in [
            0x00, 0x01, 0x03, 0x46, 0x47, 0x48, 0x65, 0xe3, 0xe7, 0xff, 0xffff,
        ] {
            assert_eq!(map.key(usage, true), None, "{usage:#x}");
        }
    }

    #[test]
    fn modifiers_are_tracked_per_key() {
        let mut map = Keymap::new(Layout::Us);
        map.key(LEFT_SHIFT, true);
        map.key(RIGHT_SHIFT, true);
        map.key(LEFT_SHIFT, false);
        assert!(map.mods().shift, "right Shift is still held");
        map.key(RIGHT_SHIFT, false);
        assert!(!map.mods().shift);
        map.key(LEFT_CTRL, true);
        map.key(LEFT_ALT, true);
        assert_eq!(
            map.mods(),
            Mods {
                shift: false,
                alt: true,
                ctrl: true
            }
        );
        map.set_layout(Layout::TurkishQ);
        assert_eq!(map.layout(), Layout::TurkishQ);
        map.key(LEFT_CTRL, false);
        map.key(LEFT_ALT, false);
        assert_eq!(map.mods(), Mods::default());
    }

    /// Press one key with AltGr held.
    fn altgr(map: &mut Keymap, usage: u16) -> String {
        map.key(RIGHT_ALT, true);
        let out = press(map, usage, false);
        map.key(RIGHT_ALT, false);
        out
    }

    #[test]
    fn german_qwertz_swaps_y_and_z_and_types_umlauts() {
        let mut map = Keymap::new(Layout::German);
        let mut text = String::new();
        for (usage, shift) in [(0x1c, false), (0x1d, false), (0x1c, true), (0x2f, false), (0x33, false),
                               (0x34, false), (0x2f, true), (0x33, true), (0x34, true), (0x2d, false), (0x2d, true),
                               (0x1f, true), (0x20, true), (0x24, true), (0x27, true), (0x30, false), (0x30, true),
                               (0x31, false), (0x32, true), (0x36, true), (0x37, true), (0x38, true), (0x35, true),
                               (ISO, false), (ISO, true)] {
            text.push_str(&press(&mut map, usage, shift));
        }
        assert_eq!(text, "zyZüöäÜÖÄß?\"§/=+*#';:_°<>");
        // AltGr's symbols; AltGr is not Alt.
        let mut sym = String::new();
        for usage in [0x14, 0x08, 0x10, 0x1f, 0x20, 0x24, 0x25, 0x26, 0x27, 0x2d, 0x30, ISO] {
            sym.push_str(&altgr(&mut map, usage));
        }
        assert_eq!(sym, "@€µ²³{[]}\\~|");
        // Caps Lock takes the umlauts too, but not ß.
        press(&mut map, CAPS_LOCK, false);
        assert_eq!(press(&mut map, 0x34, false) + &press(&mut map, 0x2d, false), "Äß");
        // Ctrl keeps the US letter: Ctrl+Z is still Ctrl+Z under QWERTZ.
        map.key(LEFT_CTRL, true);
        assert_eq!(map.key(0x1d, true), Some((Key::Char('z'), Mods { shift: false, alt: false, ctrl: true })));
    }

    #[test]
    fn german_dead_keys_compose_circumflex_acute_and_grave() {
        let mut map = Keymap::new(Layout::German);
        let mut text = String::new();
        for (dead, shift, letter, letter_shift) in [
            (0x35, false, A, false), (0x35, false, O, true),
            (0x2e, false, E, false), (0x2e, false, 0x1d, false), (0x2e, false, A, true),
            (0x2e, true, A, false), (0x2e, true, U, true),
        ] {
            assert_eq!(press(&mut map, dead, shift), "");
            assert!(map.dead_key());
            text.push_str(&press(&mut map, letter, letter_shift));
            assert!(!map.dead_key());
        }
        assert_eq!(text, "âÔéýÁàÙ");
        // Space types the sign; a letter that takes no accent comes after
        // it; a second dead key types both signs; Escape drops it.
        press(&mut map, 0x2e, false);
        assert_eq!(press(&mut map, SPACE, false), "´");
        press(&mut map, 0x2e, true);
        assert_eq!(press(&mut map, B, false), "`b");
        press(&mut map, 0x35, false);
        assert_eq!(press(&mut map, 0x2e, false), "^´");
        assert!(!map.dead_key());
        press(&mut map, 0x35, false);
        assert_eq!(press(&mut map, ESCAPE, false), "");
        assert_eq!(press(&mut map, A, false), "a");
        // Shift+^ is the degree sign, not a dead key; on Turkish Q, the
        // German keys are not dead.
        assert_eq!(press(&mut map, 0x35, true), "°");
        map.set_layout(Layout::TurkishQ);
        assert_eq!(press(&mut map, 0x2e, false), "-");
        assert!(!map.dead_key());
    }

    fn sheet_keys(code: &str) -> Keymap {
        Keymap::new(KeyLayout::find(code.as_bytes()).unwrap().into())
    }

    #[test]
    fn sheets_type_through_the_same_keymap() {
        let mut map = sheet_keys("ru");
        let text: String = [0x0a, 0x0b, 0x05, 0x07, 0x17, 0x11].map(|usage| press(&mut map, usage, false)).concat();
        assert_eq!(text, "привет");
        assert_eq!(press(&mut map, 0x0a, true), "П");
        // Shortcuts keep their places.
        map.key(LEFT_CTRL, true);
        assert_eq!(map.key(0x06, true).unwrap().0, Key::Char('c'));
        map.key(LEFT_CTRL, false);
        // French: a dead circumflex, then one that finds no letter.
        let mut map = sheet_keys("fr");
        assert_eq!(press(&mut map, 0x2f, false) + &press(&mut map, 0x08, false), "ê");
        assert_eq!(press(&mut map, 0x2f, false) + &press(&mut map, 0x2c, false), "^");
        assert_eq!(press(&mut map, 0x2f, true) + &press(&mut map, 0x07, false), "¨d");
        // Its third characters are behind AltGr, which is not Alt.
        map.key(RIGHT_ALT, true);
        assert_eq!(map.key(0x08, true), Some((Key::Char('€'), Mods::default())));
        map.key(RIGHT_ALT, false);
        // Arabic has a key for two letters.
        assert_eq!(press(&mut sheet_keys("ar"), 0x05, false), "لا");
        // Greek: the accent key and a vowel.
        let mut map = sheet_keys("gr");
        assert_eq!(press(&mut map, 0x33, false) + &press(&mut map, 0x04, false), "ά");
    }
}
