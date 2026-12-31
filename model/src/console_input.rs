//! What is typed in WolfTerminal, for the program that runs in it (ADR-0551).
//!
//! The program WolfTerminal waits for, and those it started, may read; nobody
//! else, and nothing is kept from one program to the next. From the start a
//! whole line is read at a time, which the person can still change and sees.
//! A program can ask for each key instead, and for no echo.
//!
//! Pure: what is shown goes through [`Screen`].
pub use crate::audio_service::UserMemory;
use crate::unicode_text::{cluster_width, previous_cluster};

/// `TERM_READ(at, length, ticks)`: how many bytes were read, 0 where the input
/// ended (Ctrl-D), or `EAGAIN` if nothing came in that time. With a length of 0
/// nothing is taken: how many bytes are there.
pub const SYS_TERM_READ: u64 = 98;
/// `TERM_MODE(mode or KEEP, 0, 0)`: what the mode then is, with the columns from
/// bit 16, the rows from bit 32, and from bit 48 how often Ctrl-C was pressed
/// since the program started, modulo 256.
pub const SYS_TERM_MODE: u64 = 99;

/// `TERM_WRITE(at, length, 0)`: show that much, `MOST` at the most. Whoever may
/// read may also move the cursor and choose colours; from others such bytes show
/// as marks. In between, `\n` begins a line. The answer is where the cursor then
/// is, the column with the row from bit 16 on, or 0 for others.
pub const SYS_TERM_WRITE: u64 = 100;

/// Whole lines, which the person can change until Enter.
pub const LINES: u64 = 1;
/// What is typed is shown.
pub const ECHO: u64 = 2;
/// Ctrl-C does not end the program: it is counted, and the program has to ask.
pub const NOTICE: u64 = 4;
/// Ctrl-C is a key like any other, also in the input.
pub const KEY: u64 = 8;
/// `\n` goes down and stays in its column, as the program writes `\r` itself.
pub const PLAIN: u64 = 16;
pub const KEEP: u64 = u64::MAX;
const MODES: u64 = LINES | ECHO | NOTICE | KEY | PLAIN;

/// Ctrl-C was pressed and nobody asked for the mode since.
pub const EINTR: u64 = (-4i64) as u64;
pub const EAGAIN: u64 = (-11i64) as u64;
pub const EFAULT: u64 = (-14i64) as u64;
pub const EINVAL: u64 = (-22i64) as u64;
/// The caller does not run in WolfTerminal.
pub const ENOTTY: u64 = (-25i64) as u64;

/// The longest wait, as other calls that wait (10 s).
pub const MAX_WAIT: u64 = 1000;
/// The most one call reads.
pub const MOST: usize = 1024;
const LINE: usize = 1024;
const WAITING: usize = 2048;
/// How many keys typed for lines are also kept as they came.
const AHEAD: usize = 256;
/// In the queue, where Ctrl-D ended the input.
const END: u16 = 0x100;
/// So long a program has to ask after a Ctrl-C it said it would hear of. The
/// next one ends it.
const DEAF: u64 = 200;

pub const fn is_term_call(number: u64) -> bool {
    number >= SYS_TERM_READ && number <= SYS_TERM_WRITE
}

/// Where what is typed is shown.
pub trait Screen {
    fn put(&mut self, bytes: &[u8]);
    /// The cursor's column, whether the next letter goes to the next line, and
    /// how many columns there are.
    fn place(&self) -> (usize, bool, usize);
    fn rows(&self) -> usize;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Now(u64),
    /// Asked again later.
    Wait,
}

/// What comes of keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Typed {
    Taken,
    /// The program is to be ended.
    Stop,
}

pub struct Console {
    owner: Option<u64>,
    mode: u64,
    /// The bytes to be read, from `first`.
    waiting: [u16; WAITING],
    first: usize,
    count: usize,
    /// The line being typed.
    line: [u8; LINE],
    len: usize,
    /// How much of an escape sequence was typed, where lines are read.
    escape: Escape,
    /// The keys that made the last `made` bytes to be read and the line: a
    /// program that asks for keys after they were typed gets those, also the
    /// ones that write nothing. More than there is room for: they are lost.
    ahead: [u8; AHEAD],
    typed: usize,
    made: usize,
    stops: u8,
    /// How often keys came.
    news: u64,
    /// Since when a Ctrl-C is not heard.
    unheard: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Escape {
    No,
    Begun,
    Inside,
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    pub const fn new() -> Self {
        Self {
            owner: None, mode: LINES | ECHO, waiting: [0; WAITING], first: 0, count: 0, line: [0; LINE], len: 0,
            escape: Escape::No, ahead: [0; AHEAD], typed: 0, made: 0, stops: 0, news: 0, unheard: None,
        }
    }

    /// The program WolfTerminal waits for is this one. What was typed for
    /// another is forgotten.
    pub fn belongs_to(&mut self, owner: Option<u64>) {
        if self.owner != owner {
            self.waiting.fill(0);
            self.line.fill(0);
            (self.owner, self.mode, self.first, self.count, self.len) = (owner, LINES | ECHO, 0, 0, 0);
            (self.escape, self.stops, self.unheard) = (Escape::No, 0, None);
            self.forget();
        }
    }

    fn forget(&mut self) {
        self.ahead.fill(0);
        (self.typed, self.made) = (0, 0);
    }

    /// From lines to keys: what was typed of them and not read is there at once.
    fn as_keys(&mut self) {
        let rest = self.count - self.made.min(self.count);
        if (1..=AHEAD).contains(&self.typed) && rest + self.typed <= WAITING {
            for n in rest..self.count {
                self.waiting[(self.first + n) % WAITING] = 0;
            }
            self.line.fill(0);
            (self.count, self.len) = (rest, 0);
            for n in 0..self.typed {
                self.push(u16::from(self.ahead[n]));
            }
        } else if self.room() > self.len {
            self.give();
        }
        self.forget();
    }

    pub fn owner(&self) -> Option<u64> {
        self.owner
    }

    /// Whether `\n` goes to the first column of the next line.
    pub fn returns(&self) -> bool {
        self.mode & PLAIN == 0
    }

    /// The terminal's answer to a program that asked it something. Nobody types
    /// that, so it is not shown, and who reads lines did not ask.
    pub fn answered(&mut self, bytes: &[u8]) {
        if self.mode & LINES == 0 && self.room() >= bytes.len() {
            bytes.iter().for_each(|&byte| self.push(u16::from(byte)));
        }
    }

    fn push(&mut self, what: u16) {
        if self.count < WAITING {
            self.waiting[(self.first + self.count) % WAITING] = what;
            self.count += 1;
        }
    }

    fn room(&self) -> usize {
        WAITING - self.count
    }

    /// It changes when there is something new in the terminal (`rest.rs`).
    pub fn news(&self, screen: &impl Screen) -> u64 {
        self.news << 24 | (screen.place().2 << 12 | screen.rows()) as u64
    }

    /// Keys the person pressed, as the terminal's bytes, at tick `now`.
    pub fn typed(&mut self, bytes: &[u8], now: u64, screen: &mut impl Screen) -> Typed {
        self.news += 1;
        for &byte in bytes {
            if byte == 3 && self.mode & KEY == 0 {
                if self.mode & NOTICE == 0 || self.unheard.is_some_and(|since| now.saturating_sub(since) > DEAF) {
                    return Typed::Stop;
                }
                self.show(b"^C", screen);
                (self.count, self.len, self.escape) = (0, 0, Escape::No);
                self.forget();
                self.stops = self.stops.wrapping_add(1);
                self.unheard = self.unheard.or(Some(now));
            } else if self.mode & LINES == 0 {
                if self.room() > 0 {
                    self.push(u16::from(byte));
                    self.show(if byte == b'\r' { b"\r\n" } else { core::slice::from_ref(&byte) }, screen);
                }
            } else {
                if let Some(room) = self.ahead.get_mut(self.typed) {
                    *room = byte;
                }
                self.typed = self.typed.saturating_add(1);
                let before = self.count;
                self.edit(byte, screen);
                self.made += self.count - before;
            }
        }
        Typed::Taken
    }

    fn show(&self, bytes: &[u8], screen: &mut impl Screen) {
        if self.mode & ECHO != 0 {
            screen.put(bytes);
        }
    }

    fn edit(&mut self, byte: u8, screen: &mut impl Screen) {
        match (self.escape, byte) {
            (Escape::Begun, b'[' | b'O') => return self.escape = Escape::Inside,
            (Escape::Inside, 0x20..=0x3f) => return,
            (Escape::Begun | Escape::Inside, 0x20..) => return self.escape = Escape::No,
            _ => self.escape = Escape::No,
        }
        match byte {
            0x1b => self.escape = Escape::Begun,
            b'\r' | b'\n' => {
                if self.room() <= self.len {
                    return;
                }
                self.give();
                self.push(u16::from(b'\n'));
                self.show(b"\r\n", screen);
            }
            // Ctrl-D: what is there, or the end.
            4 => {
                if self.len > 0 && self.room() > self.len {
                    self.give();
                } else if self.len == 0 {
                    self.push(END);
                }
            }
            // Backspace; Ctrl-W takes a word, Ctrl-U the line.
            8 | 0x7f => self.rub(self.before(self.len), screen),
            0x17 => {
                let mut at = self.len;
                while at > 0 && self.line[at - 1] == b' ' {
                    at -= 1;
                }
                while at > 0 && self.line[at - 1] != b' ' {
                    at -= 1;
                }
                self.rub(at, screen);
            }
            0x15 => self.rub(0, screen),
            b'\t' | 0x20.. if self.len < LINE => {
                self.line[self.len] = byte;
                self.len += 1;
                self.show(if byte == b'\t' { b" " } else { core::slice::from_ref(&byte) }, screen);
            }
            _ => {}
        }
    }

    /// The line goes to the program.
    fn give(&mut self) {
        for n in 0..self.len {
            self.push(u16::from(self.line[n]));
        }
        self.line.fill(0);
        self.len = 0;
    }

    /// Where the character before `at` begins.
    fn before(&self, at: usize) -> usize {
        match core::str::from_utf8(&self.line[..at]) {
            Ok(text) if at > 0 => previous_cluster(text, at),
            _ => at.saturating_sub(1),
        }
    }

    /// Take back what was typed from `to` on.
    fn rub(&mut self, to: usize, screen: &mut impl Screen) {
        while self.len > to {
            let at = self.before(self.len);
            let cells = core::str::from_utf8(&self.line[at..self.len]).map_or(1, |text| {
                if text == "\t" { 1 } else { cluster_width(text.chars()) }
            });
            self.line[at..self.len].fill(0);
            self.len = at;
            if self.mode & ECHO != 0 && cells > 0 {
                let (column, over, columns) = screen.place();
                // After the last column the cursor is on the letter itself, and
                // at the first one the letter is at the end of the line above.
                let up = column == 0 && !over;
                let after = if up || over { columns } else { column };
                if up {
                    screen.put(b"\x1b[A");
                }
                let mut told = [0u8; 12];
                screen.put(column_of(after.saturating_sub(cells), &mut told));
                screen.put(b"\x1b[K");
            }
        }
    }

    /// Serve the call of a program that `may` read or not, made at tick `since`;
    /// it is `now`.
    pub fn call(
        &mut self,
        may: bool,
        number: u64,
        args: [u64; 3],
        (since, now): (u64, u64),
        screen: &impl Screen,
        memory: &mut (impl UserMemory + ?Sized),
    ) -> Answer {
        if !may {
            return Answer::Now(ENOTTY);
        }
        match (number, args) {
            (SYS_TERM_READ, [_, _, ticks]) if ticks <= MAX_WAIT && self.unheard.is_some() => Answer::Now(EINTR),
            (SYS_TERM_READ, [at, length, ticks]) if ticks <= MAX_WAIT => match self.read(at, length, memory) {
                None if now.saturating_sub(since) < ticks => Answer::Wait,
                None => Answer::Now(EAGAIN),
                Some(done) => Answer::Now(done),
            },
            (SYS_TERM_MODE, [mode, 0, 0]) if mode == KEEP || mode & !MODES == 0 => {
                if mode != KEEP {
                    if self.mode & LINES != 0 && mode & LINES == 0 {
                        self.as_keys();
                    }
                    self.mode = mode;
                    self.escape = Escape::No;
                }
                self.unheard = None;
                let (_, _, columns) = screen.place();
                Answer::Now(self.mode | (columns as u64) << 16 | (screen.rows() as u64) << 32 | u64::from(self.stops) << 48)
            }
            _ => Answer::Now(EINVAL),
        }
    }

    fn read(&mut self, at: u64, length: u64, memory: &mut (impl UserMemory + ?Sized)) -> Option<u64> {
        let waiting = |n: usize| self.waiting[(self.first + n) % WAITING];
        if self.count == 0 {
            return None;
        }
        if length == 0 {
            return Some((0..self.count).take_while(|&n| waiting(n) != END).count() as u64);
        }
        if waiting(0) == END {
            self.first = (self.first + 1) % WAITING;
            self.count -= 1;
            self.was_read();
            return Some(0);
        }
        let mut bytes = [0u8; MOST];
        let mut n = 0;
        while n < MOST.min(self.count).min(usize::try_from(length).unwrap_or(MOST)) && waiting(n) != END {
            bytes[n] = waiting(n) as u8;
            n += 1;
            if bytes[n - 1] == b'\n' && self.mode & LINES != 0 {
                break;
            }
        }
        if !memory.write(at, &bytes[..n]) {
            return Some(EFAULT);
        }
        for _ in 0..n {
            self.waiting[self.first] = 0;
            self.first = (self.first + 1) % WAITING;
        }
        self.count -= n;
        self.was_read();
        Some(n as u64)
    }

    /// Of keys that made a line that was read, none come again.
    fn was_read(&mut self) {
        if self.count == 0 && self.len == 0 && self.escape == Escape::No {
            self.forget();
        } else if self.count < self.made {
            (self.typed, self.made) = (usize::MAX, self.count);
        }
    }
}

/// The sequence that puts the cursor at `column`, from 0.
fn column_of(column: usize, out: &mut [u8; 12]) -> &[u8] {
    let mut n = column.min(9999) + 1;
    let mut at = out.len() - 1;
    out[at] = b'G';
    while n > 0 {
        at -= 1;
        out[at] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    at -= 2;
    out[at..at + 2].copy_from_slice(b"\x1b[");
    &out[at..]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of ten columns and its cursor, as the terminal keeps them.
    #[derive(Default)]
    struct Paper {
        rows: Vec<Vec<char>>,
        row: usize,
        column: usize,
        over: bool,
        left: Vec<u8>,
    }

    impl Paper {
        fn new() -> Self {
            Self { rows: vec![vec![' '; 10]; 6], ..Self::default() }
        }
        fn text(&self) -> String {
            self.rows.iter().map(|row| row.iter().collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("|").trim_end_matches('|').into()
        }
        fn letter(&mut self, ch: char) {
            let width = crate::unicode_text::width(ch);
            if width == 0 {
                return;
            }
            if self.over || self.column + width > 10 {
                (self.row, self.column, self.over) = (self.row + 1, 0, false);
            }
            self.rows[self.row][self.column] = ch;
            if width == 2 {
                self.rows[self.row][self.column + 1] = '\u{ffff}';
            }
            self.column += width;
            if self.column == 10 {
                (self.column, self.over) = (9, true);
            }
        }
    }

    impl Screen for Paper {
        fn put(&mut self, bytes: &[u8]) {
            if let Some(n) = bytes.strip_prefix(b"\x1b[").and_then(|b| b.strip_suffix(b"G")) {
                self.column = core::str::from_utf8(n).unwrap().parse::<usize>().unwrap() - 1;
                return self.over = false;
            }
            match bytes {
                b"\x1b[A" => self.row -= 1,
                b"\x1b[K" => self.rows[self.row][self.column..].fill(' '),
                b"\r\n" => (self.row, self.column, self.over) = (self.row + 1, 0, false),
                _ => {
                    self.left.extend(bytes);
                    if let Ok(text) = String::from_utf8(self.left.clone()) {
                        self.left.clear();
                        text.chars().for_each(|ch| self.letter(ch));
                    }
                }
            }
        }
        fn place(&self) -> (usize, bool, usize) {
            (self.column, self.over, 10)
        }
        fn rows(&self) -> usize {
            6
        }
    }

    struct Memory(Vec<u8>);

    impl UserMemory for Memory {
        fn read(&mut self, _: u64, _: &mut [u8]) -> bool {
            false
        }
        fn write(&mut self, at: u64, bytes: &[u8]) -> bool {
            at == 8 && { self.0 = bytes.to_vec(); true }
        }
    }

    struct Desk(Console, Paper);

    impl Desk {
        fn new() -> Self {
            let mut console = Console::new();
            console.belongs_to(Some(7));
            Self(console, Paper::new())
        }
        fn type_(&mut self, text: &str) {
            assert_eq!(self.0.typed(text.as_bytes(), 0, &mut self.1), Typed::Taken);
        }
        fn read(&mut self, most: u64) -> Result<String, u64> {
            let mut memory = Memory(vec![]);
            match self.0.call(true, SYS_TERM_READ, [8, most, 0], (0, 0), &self.1, &mut memory) {
                Answer::Now(n) if n == memory.0.len() as u64 => Ok(String::from_utf8(memory.0).unwrap()),
                Answer::Now(n) => Err(n),
                Answer::Wait => panic!(),
            }
        }
        fn mode(&mut self, mode: u64) -> u64 {
            match self.0.call(true, SYS_TERM_MODE, [mode, 0, 0], (0, 0), &self.1, &mut Memory(vec![])) {
                Answer::Now(told) => told,
                Answer::Wait => panic!(),
            }
        }
    }

    #[test]
    fn a_key_is_news_and_reading_is_none() {
        let mut desk = Desk::new();
        let before = desk.0.news(&desk.1);
        desk.type_("a\r");
        let told = desk.0.news(&desk.1);
        assert_ne!(told, before);
        desk.read(9).unwrap();
        assert_eq!(desk.0.news(&desk.1), told);
    }

    #[test]
    fn a_line_is_read_once_it_is_whole() {
        let mut desk = Desk::new();
        desk.type_("ab");
        assert_eq!((desk.read(9), desk.1.text().as_str()), (Err(EAGAIN), "ab"));
        desk.type_("c\x1b[A\x1bOB\rnext\r");
        assert_eq!(desk.1.text(), "abc|next");
        // A line at a time, however much is asked for, and the rest of it later.
        assert_eq!((desk.read(9), desk.read(2), desk.read(9), desk.read(9)), (Ok("abc\n".into()), Ok("ne".into()), Ok("xt\n".into()), Err(EAGAIN)));
        // Ctrl-D gives what is there, and at the start of a line it is the end.
        desk.type_("x\x04\x04");
        assert_eq!((desk.read(9), desk.read(9), desk.read(9)), (Ok("x".into()), Ok("".into()), Err(EAGAIN)));
    }

    #[test]
    fn what_is_taken_back_leaves_the_screen_and_the_line() {
        for (typed, line, shown) in [
            ("abc\x7f\x7fd\r", "ad\n", "ad"),
            ("\x7f\x7fa\r", "a\n", "a"),
            ("12345678901\x7f\x7f\x7fx\r", "12345678x\n", "12345678x"),
            ("1234567890\x7fx\r", "123456789x\n", "123456789x"),
            ("漢字\x7fx\r", "漢x\n", "漢\u{ffff}x"),
            ("12345678漢\x7fx\r", "12345678x\n", "12345678x"),
            ("e\u{301}\x7fx\r", "x\n", "x"),
            ("one two  \x17x\r", "one x\n", "one x"),
            ("one\x15x\r", "x\n", "x"),
        ] {
            let mut desk = Desk::new();
            desk.type_(typed);
            assert_eq!((desk.read(99), desk.1.text().as_str()), (Ok(line.into()), shown), "{typed:?}");
        }
    }

    #[test]
    fn a_program_can_have_each_key_and_show_nothing() {
        let mut desk = Desk::new();
        desk.type_("a");
        assert_eq!(desk.mode(0), 10 << 16 | 6 << 32);
        desk.type_("\x1b[A\x7f\r\x04");
        assert_eq!((desk.read(99), desk.1.text().as_str()), (Ok("a\x1b[A\x7f\r\x04".into()), "a"));
        // A password's line can be changed too, and nobody sees it.
        desk.mode(LINES);
        desk.type_("wolg\x7ff\r");
        assert_eq!((desk.read(99), desk.1.text().as_str()), (Ok("wolf\n".into()), "a"));
        assert!(desk.0.line.iter().all(|&b| b == 0) && desk.0.waiting.iter().all(|&b| b == 0), "nor is it left behind");
        desk.0.answered(b"\x1b[1;1R");
        assert_eq!((desk.read(9), desk.0.returns()), (Err(EAGAIN), true));
        desk.mode(PLAIN);
        desk.0.answered(b"\x1b[1;1R");
        assert_eq!((desk.read(9), desk.0.returns()), (Ok("\x1b[1;1R".into()), false));
        assert_eq!(desk.mode(32), EINVAL);
    }

    #[test]
    fn keys_typed_before_a_program_asks_for_keys_are_not_lost() {
        let mut desk = Desk::new();
        // It had keys, starts another program, and will have keys again.
        desk.mode(0);
        desk.type_("k");
        desk.mode(LINES);
        desk.type_("x\x1b[A\r\x1b[Bab\x7f");
        desk.mode(0);
        assert_eq!(desk.read(99), Ok("kx\x1b[A\r\x1b[Bab\x7f".into()));
        assert!(desk.0.ahead.iter().all(|&b| b == 0) && desk.0.waiting.iter().all(|&b| b == 0) && desk.0.line.iter().all(|&b| b == 0));
        // A line that was read does not come again, nor one that was begun by then as keys.
        desk.mode(LINES);
        desk.type_("one\rtwo\rth\x1b[A");
        assert_eq!(desk.read(99), Ok("one\n".into()));
        desk.mode(0);
        assert_eq!(desk.read(99), Ok("two\nth".into()));
        desk.mode(LINES);
        desk.type_("a\r\x04");
        assert_eq!((desk.read(99), desk.read(99)), (Ok("a\n".into()), Ok("".into())));
        desk.type_("\x1b[C");
        desk.mode(0);
        assert_eq!(desk.read(99), Ok("\x1b[C".into()), "all was read: the next are kept again");
        // Too many: then as lines have them.
        desk.mode(LINES);
        desk.type_(&"y".repeat(AHEAD));
        desk.type_("\x1b[A\r");
        desk.mode(0);
        assert_eq!(desk.read(999), Ok("y".repeat(AHEAD) + "\n"));
        desk.mode(LINES);
        desk.type_("z");
        desk.mode(0);
        desk.0.belongs_to(Some(9));
        assert!(desk.0.ahead.iter().all(|&b| b == 0));
    }

    #[test]
    fn ctrl_c_ends_the_program_unless_it_hears_of_it() {
        let mut desk = Desk::new();
        assert_eq!(desk.0.typed(b"ab\x03cd", 0, &mut desk.1), Typed::Stop);
        desk.mode(LINES | ECHO | NOTICE);
        desk.type_("ab\x03\r");
        assert_eq!(desk.read(9), Err(EINTR));
        assert_eq!(desk.mode(KEEP) >> 48, 1);
        assert_eq!(desk.read(9), Ok("\n".into()), "the line is given up");
        assert_eq!(desk.mode(KEEP) >> 48, 1);
        // Nobody asks: the second one in time is another notice, a later one ends it.
        assert_eq!(desk.0.typed(b"\x03", 10, &mut desk.1), Typed::Taken);
        assert_eq!(desk.0.typed(b"\x03", 10 + DEAF, &mut desk.1), Typed::Taken);
        assert_eq!(desk.0.typed(b"\x03", 11 + DEAF, &mut desk.1), Typed::Stop);
        desk.mode(KEY);
        desk.type_("\x03");
        assert_eq!(desk.read(9), Ok("\x03".into()));
    }

    #[test]
    fn only_who_may_reads_and_the_next_program_finds_nothing() {
        let mut desk = Desk::new();
        desk.type_("secret\rmore");
        for number in [SYS_TERM_READ, SYS_TERM_MODE] {
            assert_eq!(desk.0.call(false, number, [8, 0, 0], (0, 0), &desk.1, &mut Memory(vec![])), Answer::Now(ENOTTY));
        }
        desk.mode(0);
        desk.0.belongs_to(Some(7));
        assert_eq!(desk.read(0), Err(11), "how much there is");
        desk.0.belongs_to(None);
        desk.0.belongs_to(Some(8));
        assert_eq!((desk.read(9), desk.mode(KEEP) & MODES), (Err(EAGAIN), LINES | ECHO));
        assert!(desk.0.waiting.iter().all(|&b| b == 0) && desk.0.line.iter().all(|&b| b == 0));
    }

    #[test]
    fn it_waits_as_long_as_asked_and_holds_what_it_can() {
        let mut desk = Desk::new();
        let ask = |desk: &mut Desk, args, now| desk.0.call(true, SYS_TERM_READ, args, (5, now), &desk.1, &mut Memory(vec![]));
        assert_eq!((ask(&mut desk, [8, 1, 3], 7), ask(&mut desk, [8, 1, 3], 8)), (Answer::Wait, Answer::Now(EAGAIN)));
        assert_eq!(ask(&mut desk, [8, 1, MAX_WAIT + 1], 5), Answer::Now(EINVAL));
        desk.mode(LINES);
        for _ in 0..5 {
            desk.type_(&"y".repeat(LINE + 9));
            desk.type_("\r");
        }
        // Two lines do not fit with their ends: the second one waits for room.
        assert_eq!((desk.read(MOST as u64 + 1).unwrap().len(), desk.read(9)), (MOST, Ok("\n".into())));
        desk.type_("\r");
        assert_eq!(desk.read(9999).unwrap().len(), LINE);
        desk.type_("z\r");
        assert_eq!(ask(&mut desk, [9, 1, 0], 5), Answer::Now(EFAULT));
        assert_eq!(desk.read(9), Ok("\n".into()), "a wrong address loses nothing");
    }
}
