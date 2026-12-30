//! What a program for Linux sets of its terminal (`termios`), and what that means
//! for WolfTerminal (ADR-0551). The processes of a family have one terminal: its
//! settings are words that each of them can reach.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// `struct termios` as `TCGETS` has it: four words of flags, the line's kind and
/// what the special keys are. `TCGETS2` has two speeds more.
pub const SIZE: usize = 36;
pub const SIZE2: usize = 44;
const KEYS: usize = 19;

mod input {
    pub const ICRNL: u32 = 0o400;
    pub const IXON: u32 = 0o2000;
    pub const IUTF8: u32 = 0o40000;
}
mod output {
    pub const OPOST: u32 = 1;
    pub const ONLCR: u32 = 4;
}
mod local {
    pub const ISIG: u32 = 1;
    pub const ICANON: u32 = 2;
    pub const ECHO: u32 = 0o10;
    pub const ECHOE: u32 = 0o20;
    pub const ECHOK: u32 = 0o40;
    pub const ECHOCTL: u32 = 0o1000;
    pub const ECHOKE: u32 = 0o4000;
    pub const IEXTEN: u32 = 0o100000;
}
/// B38400, eight bits, reading, no modem.
const CONTROL: u32 = 0o17 | 0o60 | 0o200 | 0o4000;
const SPEED: u32 = 38400;
const VTIME: usize = 5;
const VMIN: usize = 6;
/// Ctrl-C, Ctrl-\, Backspace, Ctrl-U, Ctrl-D and so on, as Linux begins.
const AT_FIRST: [u8; KEYS] = [3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0];

/// WolfOS's modes, as `TERM_MODE` has them.
pub mod mode {
    pub const LINES: u64 = 1;
    pub const ECHO: u64 = 2;
    pub const NOTICE: u64 = 4;
    pub const KEY: u64 = 8;
    pub const PLAIN: u64 = 16;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub input: u32,
    pub output: u32,
    pub control: u32,
    pub local: u32,
    pub keys: [u8; KEYS],
}

impl Settings {
    pub const FIRST: Self = Self {
        input: input::ICRNL | input::IXON | input::IUTF8,
        output: output::OPOST | output::ONLCR,
        control: CONTROL,
        local: local::ISIG | local::ICANON | local::ECHO | local::ECHOE | local::ECHOK | local::ECHOCTL | local::ECHOKE | local::IEXTEN,
        keys: AT_FIRST,
    };

    pub fn of(bytes: &[u8; SIZE]) -> Self {
        let word = |n: usize| u32::from_le_bytes([bytes[n * 4], bytes[n * 4 + 1], bytes[n * 4 + 2], bytes[n * 4 + 3]]);
        let mut keys = [0; KEYS];
        keys.copy_from_slice(&bytes[17..SIZE]);
        Self { input: word(0), output: word(1), control: word(2), local: word(3), keys }
    }

    /// With the speeds of `TCGETS2`; the first `SIZE` bytes are `TCGETS`'.
    pub fn bytes(&self) -> [u8; SIZE2] {
        let mut bytes = [0; SIZE2];
        for (n, word) in [self.input, self.output, self.control, self.local].into_iter().enumerate() {
            bytes[n * 4..n * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes[17..SIZE].copy_from_slice(&self.keys);
        for at in [SIZE, SIZE + 4] {
            bytes[at..at + 4].copy_from_slice(&SPEED.to_le_bytes());
        }
        bytes
    }

    pub fn reads_lines(&self) -> bool {
        self.local & local::ICANON != 0
    }

    /// What WolfTerminal has to do for it.
    pub fn mode(&self) -> u64 {
        let when = |is: bool, mode| if is { mode } else { 0 };
        when(self.reads_lines(), mode::LINES)
            | when(self.local & local::ECHO != 0, mode::ECHO)
            | if self.local & local::ISIG != 0 { mode::NOTICE } else { mode::KEY }
            | when(self.output & (output::OPOST | output::ONLCR) != output::OPOST | output::ONLCR, mode::PLAIN)
    }

    /// Enter is the end of a line for most, also where they read each key.
    pub fn heard(&self, bytes: &mut [u8]) {
        if !self.reads_lines() && self.input & input::ICRNL != 0 {
            bytes.iter_mut().filter(|b| **b == b'\r').for_each(|b| *b = b'\n');
        }
    }

    /// How long one read waits for a key, in tenths of a second; None as long as
    /// it takes.
    pub fn patience(&self) -> Option<u64> {
        (!self.reads_lines() && self.keys[VMIN] == 0).then_some(self.keys[VTIME].into())
    }
}

/// What the family knows of its terminal: `SHARED` words, zero at first.
#[derive(Clone, Copy)]
pub struct Shared<'a>(&'a [AtomicU32; SHARED]);
pub const SHARED: usize = 16;
const KNOWN: usize = 0;
const FLAGS: usize = 1;
const KEYS_AT: usize = 5;
const GROUP: usize = 10;
const STOPS: usize = 11;
const COLUMNS_ROWS: usize = 12;

impl<'a> Shared<'a> {
    pub const fn new(words: &'a [AtomicU32; SHARED]) -> Self {
        Self(words)
    }

    pub fn settings(&self) -> Settings {
        let word = |n: usize| self.0[n].load(Relaxed);
        if word(KNOWN) == 0 {
            return Settings::FIRST;
        }
        let mut keys = [0; KEYS];
        for (n, key) in keys.iter_mut().enumerate() {
            *key = (word(KEYS_AT + n / 4) >> (n % 4 * 8)) as u8;
        }
        Settings { input: word(FLAGS), output: word(FLAGS + 1), control: word(FLAGS + 2), local: word(FLAGS + 3), keys }
    }

    pub fn set(&self, to: &Settings) {
        for (n, word) in [to.input, to.output, to.control, to.local].into_iter().enumerate() {
            self.0[FLAGS + n].store(word, Relaxed);
        }
        for (n, part) in to.keys.chunks(4).enumerate() {
            self.0[KEYS_AT + n].store(part.iter().rev().fold(0, |all, &key| all << 8 | u32::from(key)), Relaxed);
        }
        self.0[KNOWN].store(1, Relaxed);
    }

    /// The group that keys are for; 0 if nobody said.
    pub fn group(&self) -> u32 {
        self.0[GROUP].load(Relaxed)
    }
    pub fn set_group(&self, group: u32) {
        self.0[GROUP].store(group, Relaxed);
    }

    /// WolfTerminal counts so many Ctrl-C by now: whether this is the first one
    /// to see it, who then tells the others.
    pub fn stopped(&self, stops: u8) -> bool {
        let before = self.0[STOPS].load(Relaxed);
        before != u32::from(stops) && self.0[STOPS].compare_exchange(before, stops.into(), Relaxed, Relaxed).is_ok()
    }

    /// The same of another size. The first one it has is none.
    pub fn resized(&self, columns: u16, rows: u16) -> bool {
        let (before, now) = (self.0[COLUMNS_ROWS].load(Relaxed), u32::from(columns) << 16 | u32::from(rows));
        before != now && self.0[COLUMNS_ROWS].compare_exchange(before, now, Relaxed, Relaxed).is_ok() && before != 0
    }

    /// A family begins with what its first process has.
    pub fn take_over(&self, from: &Shared<'_>) {
        for (to, from) in self.0.iter().zip(from.0) {
            to.store(from.load(Relaxed), Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> [AtomicU32; SHARED] {
        core::array::from_fn(|_| AtomicU32::new(0))
    }

    #[test]
    fn settings_go_through_bytes_and_shared_words() {
        let bytes = Settings::FIRST.bytes();
        // What `stty -a` shows of a new terminal of Linux.
        assert_eq!(bytes[..16], [0, 0x45, 0, 0, 5, 0, 0, 0, 0xbf, 8, 0, 0, 0x3b, 0x8a, 0, 0]);
        assert_eq!((bytes[16], bytes[17], bytes[19], bytes[23]), (0, 3, 127, 1));
        assert_eq!(bytes[36..40], 38400u32.to_le_bytes());
        let first: &[u8; SIZE] = bytes.first_chunk().unwrap();
        assert_eq!(Settings::of(first), Settings::FIRST);
        let words = words();
        let shared = Shared::new(&words);
        assert_eq!(shared.settings(), Settings::FIRST);
        let mut other = Settings::FIRST;
        (other.local, other.keys[18], other.keys[0]) = (0x55, 9, 200);
        shared.set(&other);
        assert_eq!(shared.settings(), other);
    }

    #[test]
    fn wolf_terminal_does_what_is_set() {
        use mode::*;
        let mut s = Settings::FIRST;
        assert_eq!((s.mode(), s.patience()), (LINES | ECHO | NOTICE, None));
        let mut bytes = *b"a\r";
        s.heard(&mut bytes);
        assert_eq!(&bytes, b"a\r", "lines have their end already");
        // As `cfmakeraw` leaves it.
        s.local &= !(local::ECHO | local::ICANON | local::ISIG | local::IEXTEN);
        s.output &= !output::OPOST;
        assert_eq!((s.mode(), s.patience()), (KEY | PLAIN, None));
        s.heard(&mut bytes);
        assert_eq!(&bytes, b"a\n");
        s.input &= !input::ICRNL;
        (s.keys[VMIN], s.keys[VTIME]) = (0, 5);
        bytes = *b"a\r";
        s.heard(&mut bytes);
        assert_eq!((&bytes, s.patience()), (b"a\r", Some(5)));
        s.local |= local::ICANON;
        assert_eq!(s.patience(), None);
    }

    #[test]
    fn one_of_the_family_tells_the_others() {
        let (own, all) = (words(), words());
        let (own, all) = (Shared::new(&own), Shared::new(&all));
        assert!(!own.resized(80, 25) && !own.resized(80, 25) && own.resized(80, 24));
        assert!(!own.stopped(0) && own.stopped(1) && !own.stopped(1));
        own.set_group(7);
        all.take_over(&own);
        assert!(!all.stopped(1) && all.stopped(2) && !all.resized(80, 24) && all.group() == 7);
        assert_eq!(all.settings(), Settings::FIRST);
    }
}
