//! WolfShell: the command line behind the desktop terminal (ADR-0328).
//!
//! The terminal window hands it the bytes a key produced (UTF-8 text,
//! Enter as `\r`, Backspace as DEL, escape sequences for the other keys);
//! it edits one line, echoes what the terminal must show, and on Enter runs
//! the line. Commands are the same exact names the COM1 console accepts
//! (`shell_command`), plus `layout tr`, `layout us`, `layout de` and the `font` diagnostic.
//! Anything it cannot do itself (halting, power, a layout change) comes back as an [`Action`]
//! for the kernel; the machine's figures come from a [`Facts`] snapshot the
//! kernel reads at that moment.
//!
//! Pure: no devices, no allocation, bounded output.

#[cfg(test)]
#[path = "shell_command.rs"]
mod shell_command;

#[cfg(not(test))]
use crate::shell_command;
use shell_command::Command;

/// Longest line the shell keeps, in bytes.
pub const LINE: usize = 64;
/// Most bytes one call can ask the terminal to show.
pub const OUTPUT: usize = 1024;
/// Bounded, volatile command history, newest first when recalled.
const HISTORY: usize = 16;
const COMPLETIONS: &[&[u8]] = &[
    b"help", b"about", b"cpu", b"pci", b"mem", b"status", b"clear",
    b"layout tr", b"layout us", b"layout de", b"font", b"halt", b"poweroff", b"reboot",
];

pub const PROMPT: &[u8] = b"\x1b[1;32mwolf\x1b[m:\x1b[1;34m~\x1b[m$ ";
pub const BANNER: &[u8] = b"\x1b[1mWolfOS\x1b[m desktop terminal. Type \x1b[1mhelp\x1b[m for commands.\r\n";

/// The machine as the kernel saw it when the command ran.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Facts {
    pub cpus: usize,
    pub width: u64,
    pub height: u64,
    pub pci_devices: usize,
    pub pci_displays: usize,
    pub pci_networks: usize,
    pub pci_storage: usize,
    pub total_frames: usize,
    pub metadata_frames: usize,
    pub allocated_frames: usize,
    /// Whether the firmware gave a power plan (FADT and `\_S5`).
    pub power_plan: bool,
}

/// What the kernel must do after the shell's output is shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Halt,
    Poweroff,
    Reboot,
    /// Switch the terminal's keyboard layout.
    Layout(KeyLayout),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyLayout {
    Us,
    TurkishQ,
    /// German QWERTZ.
    German,
}

/// The result of one call: bytes for the terminal, the command that ran
/// (by name), and the kernel's part.
pub struct Reply {
    bytes: [u8; OUTPUT],
    len: usize,
    truncated: bool,
    pub ran: Option<&'static str>,
    pub action: Action,
}

impl Reply {
    const fn new() -> Self {
        Self { bytes: [0; OUTPUT], len: 0, truncated: false, ran: None, action: Action::None }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// Output did not fit and was cut at a character boundary.
    #[cfg(test)]
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.truncated {
            return;
        }
        let room = OUTPUT - self.len;
        if bytes.len() <= room {
            self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        } else {
            self.truncated = true;
        }
    }

    fn number(&mut self, mut value: u64) {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.put(&digits[at..]);
    }

    fn field(&mut self, name: &[u8], value: u64) {
        self.put(b"  ");
        self.put(name);
        self.put(b": ");
        self.number(value);
        self.put(b"\r\n");
    }
}

/// A saved line owns its storage; edits to a recalled line cannot mutate it.
#[derive(Clone, Copy)]
struct SavedLine {
    bytes: [u8; LINE],
    len: usize,
    cursor: usize,
}

impl SavedLine {
    const EMPTY: Self = Self { bytes: [0; LINE], len: 0, cursor: 0 };
}

/// The shell's line and state.
pub struct Shell {
    line: [u8; LINE],
    len: usize,
    cursor: usize,
    /// The line outgrew LINE; it runs as too long, never truncated.
    overflow: bool,
    /// A malformed UTF-8 input cannot be silently discarded into a command.
    invalid: bool,
    pending: [u8; 4],
    pending_len: usize,
    pending_need: usize,
    escape: Escape,
    escape_params: [u8; 5],
    escape_len: usize,
    history: [SavedLine; HISTORY],
    history_count: usize,
    history_next: usize,
    /// Zero is the editable draft, one is newest history, and so on.
    history_pos: usize,
    draft: SavedLine,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Escape {
    No,
    Started,
    Sequence,
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

impl Shell {
    pub const fn new() -> Self {
        Self {
            line: [0; LINE], len: 0, cursor: 0, overflow: false, invalid: false,
            pending: [0; 4], pending_len: 0, pending_need: 0,
            escape: Escape::No, escape_params: [0; 5], escape_len: 0,
            history: [SavedLine::EMPTY; HISTORY], history_count: 0,
            history_next: 0, history_pos: 0, draft: SavedLine::EMPTY,
        }
    }

    /// The banner and the first prompt.
    pub fn start(&self) -> Reply {
        let mut reply = Reply::new();
        reply.put(BANNER);
        reply.put(PROMPT);
        reply
    }

    /// The line as typed so far.
    #[cfg(test)]
    pub fn line(&self) -> &[u8] {
        &self.line[..self.len]
    }

    /// Bytes a key produced. `facts` is read only if a command runs.
    pub fn input(&mut self, bytes: &[u8], facts: impl FnOnce() -> Facts) -> Reply {
        let mut reply = Reply::new();
        let mut facts = Some(facts);
        for &byte in bytes {
            // Cancellation also recovers from incomplete key sequences and
            // incomplete UTF-8. No partial command may run after cancellation.
            if byte == 0x03 {
                self.move_to(self.len, &mut reply);
                reply.put(b"^C\r\n");
                reply.put(PROMPT);
                self.reset_line();
                continue;
            }
            match self.escape {
                Escape::Started => {
                    self.escape = match byte {
                        b'[' | b'O' => { self.escape_len = 0; Escape::Sequence }
                        0x1b => Escape::Started,
                        _ => Escape::No,
                    };
                    continue;
                }
                Escape::Sequence => {
                    if byte == 0x1b {
                        self.escape = Escape::Started;
                    } else if (0x40..=0x7e).contains(&byte) {
                        self.escape = Escape::No;
                        self.edit_key(byte, &mut reply);
                    } else if self.escape_len < self.escape_params.len() {
                        self.escape_params[self.escape_len] = byte;
                        self.escape_len += 1;
                    } else {
                        // Drain an overlong sequence, without interpreting it.
                        self.escape_len = self.escape_params.len() + 1;
                    }
                    continue;
                }
                Escape::No => {}
            }
            if self.pending_need != 0 {
                if byte & 0xc0 == 0x80 {
                    self.pending[self.pending_len] = byte;
                    self.pending_len += 1;
                    if self.pending_len == self.pending_need {
                        let pending = self.pending;
                        let n = self.pending_len;
                        self.pending_need = 0;
                        self.pending_len = 0;
                        if core::str::from_utf8(&pending[..n]).is_ok() {
                            self.insert(&pending[..n], &mut reply);
                        } else {
                            self.invalid = true;
                        }
                    }
                    continue;
                }
                self.pending_need = 0;
                self.pending_len = 0;
                self.invalid = true;
            }
            match byte {
                0x1b => self.escape = Escape::Started,
                b'\r' | b'\n' => {
                    self.move_to(self.len, &mut reply);
                    reply.put(b"\r\n");
                    // Neither a truncated nor malformed line is executable.
                    if self.invalid && !self.overflow {
                        reply.ran = Some("unknown");
                        reply.put(b"invalid UTF-8 input\r\n");
                    } else {
                        let read = facts.take().map(|facts| facts());
                        self.run(read.unwrap_or_default(), &mut reply);
                    }
                    if !self.overflow && !self.invalid {
                        self.remember();
                    }
                    self.reset_line();
                    if reply.action != Action::Halt {
                        reply.put(PROMPT);
                    }
                    break;
                }
                0x0c => {
                    reply.put(b"\x1b[2J\x1b[H");
                    self.redraw(&mut reply, false);
                }
                _ if self.overflow || self.invalid => {}
                0x7f | 0x08 => self.backspace(&mut reply),
                0x01 => self.move_to(0, &mut reply), // Ctrl-A
                0x05 => self.move_to(self.len, &mut reply), // Ctrl-E
                0x10 => self.recall(true, &mut reply), // Ctrl-P
                0x0e => self.recall(false, &mut reply), // Ctrl-N
                0x0b => { // Ctrl-K: delete to end
                    self.len = self.cursor;
                    self.redraw(&mut reply, true);
                }
                0x15 => { // Ctrl-U: delete to beginning
                    self.line.copy_within(self.cursor..self.len, 0);
                    self.len -= self.cursor;
                    self.cursor = 0;
                    self.redraw(&mut reply, true);
                }
                b'\t' => self.complete(&mut reply),
                0x20..=0x7e => self.insert(&[byte], &mut reply),
                0xc2..=0xf4 => {
                    self.pending[0] = byte;
                    self.pending_len = 1;
                    self.pending_need = match byte {
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        _ => 4,
                    };
                }
                0x80..=0xff => self.invalid = true,
                _ => {}
            }
        }
        reply
    }

    fn reset_line(&mut self) {
        self.len = 0;
        self.cursor = 0;
        self.overflow = false;
        self.invalid = false;
        self.pending_len = 0;
        self.pending_need = 0;
        self.escape = Escape::No;
        self.escape_len = 0;
        self.history_pos = 0;
        self.draft = SavedLine::EMPTY;
    }

    fn snapshot(&self) -> SavedLine {
        SavedLine { bytes: self.line, len: self.len, cursor: self.cursor }
    }

    fn restore(&mut self, saved: SavedLine, reply: &mut Reply) {
        self.line = saved.bytes;
        self.len = saved.len;
        self.cursor = saved.cursor;
        self.redraw(reply, true);
    }

    fn remember(&mut self) {
        let line = trim(&self.line[..self.len]);
        // Never put shutdown commands into history. Their exact names still
        // work when explicitly typed, but cannot be accidentally recalled.
        if line.is_empty() || matches!(line, b"halt" | b"poweroff" | b"reboot") {
            return;
        }
        let mut saved = SavedLine::EMPTY;
        saved.len = line.len();
        saved.cursor = saved.len;
        saved.bytes[..saved.len].copy_from_slice(line);
        if self.history_count != 0 {
            let last = &self.history[(self.history_next + HISTORY - 1) % HISTORY];
            if last.bytes[..last.len] == saved.bytes[..saved.len] {
                return;
            }
        }
        self.history[self.history_next] = saved;
        self.history_next = (self.history_next + 1) % HISTORY;
        self.history_count = (self.history_count + 1).min(HISTORY);
    }

    fn recall(&mut self, older: bool, reply: &mut Reply) {
        if older {
            if self.history_pos == self.history_count {
                return;
            }
            if self.history_pos == 0 {
                self.draft = self.snapshot();
            }
            self.history_pos += 1;
        } else {
            if self.history_pos == 0 {
                return;
            }
            self.history_pos -= 1;
        }
        let saved = if self.history_pos == 0 {
            self.draft
        } else {
            self.history[(self.history_next + HISTORY - self.history_pos) % HISTORY]
        };
        self.restore(saved, reply);
    }

    fn edit_key(&mut self, final_byte: u8, reply: &mut Reply) {
        if self.overflow || self.invalid || self.escape_len > self.escape_params.len() {
            return;
        }
        match (&self.escape_params[..self.escape_len], final_byte) {
            (b"", b'A') => self.recall(true, reply),
            (b"", b'B') => self.recall(false, reply),
            (b"", b'C') => self.move_to(self.next_boundary(), reply),
            (b"", b'D') => self.move_to(self.previous_boundary(), reply),
            (b"", b'H') | (b"1" | b"7", b'~') => self.move_to(0, reply),
            (b"", b'F') | (b"4" | b"8", b'~') => self.move_to(self.len, reply),
            (b"3", b'~') if self.cursor < self.len => {
                let end = self.next_boundary();
                self.line.copy_within(end..self.len, self.cursor);
                self.len -= end - self.cursor;
                self.redraw(reply, true);
            }
            _ => {}
        }
    }

    fn previous_boundary(&self) -> usize {
        let mut cut = self.cursor;
        while cut > 0 {
            cut -= 1;
            if self.line[cut] & 0xc0 != 0x80 {
                break;
            }
        }
        cut
    }

    fn next_boundary(&self) -> usize {
        let mut end = self.cursor;
        if end < self.len {
            end += 1;
            while end < self.len && self.line[end] & 0xc0 == 0x80 {
                end += 1;
            }
        }
        end
    }

    fn cells(bytes: &[u8]) -> usize {
        // WolfTerminal prints each UTF-8 code point in one cell (including
        // its fallback glyph). All editing positions are code point boundaries.
        bytes.iter().filter(|&&b| b & 0xc0 != 0x80).count()
    }

    fn shift_cursor(reply: &mut Reply, count: usize, direction: &[u8]) {
        if count != 0 {
            reply.put(b"\x1b[");
            reply.number(count as u64);
            reply.put(direction);
        }
    }

    fn move_to(&mut self, pos: usize, reply: &mut Reply) {
        if pos < self.cursor {
            Self::shift_cursor(reply, Self::cells(&self.line[pos..self.cursor]), b"D");
        } else if pos > self.cursor {
            Self::shift_cursor(reply, Self::cells(&self.line[self.cursor..pos]), b"C");
        }
        self.cursor = pos;
    }

    fn redraw(&self, reply: &mut Reply, erase_tail: bool) {
        reply.put(b"\r");
        reply.put(PROMPT);
        reply.put(&self.line[..self.len]);
        if erase_tail {
            reply.put(b"\x1b[K");
        }
        Self::shift_cursor(reply, Self::cells(&self.line[self.cursor..self.len]), b"D");
    }

    fn insert(&mut self, bytes: &[u8], reply: &mut Reply) {
        if self.overflow || self.invalid {
            return;
        }
        if bytes.len() > LINE - self.len {
            self.overflow = true;
            return;
        }
        let append = self.cursor == self.len;
        self.line.copy_within(self.cursor..self.len, self.cursor + bytes.len());
        self.line[self.cursor..self.cursor + bytes.len()].copy_from_slice(bytes);
        self.cursor += bytes.len();
        self.len += bytes.len();
        if append {
            reply.put(bytes);
        } else {
            self.redraw(reply, true);
        }
    }

    fn backspace(&mut self, reply: &mut Reply) {
        if self.cursor == 0 {
            return;
        }
        let at_end = self.cursor == self.len;
        let cut = self.previous_boundary();
        self.line.copy_within(self.cursor..self.len, cut);
        self.len -= self.cursor - cut;
        self.cursor = cut;
        if at_end {
            reply.put(b"\x08 \x08");
        } else {
            self.redraw(reply, true);
        }
    }

    fn complete(&mut self, reply: &mut Reply) {
        if self.cursor != self.len || self.len == 0 {
            return;
        }
        // Only unique matches extend the line. Tab never runs a command.
        let prefix = self.snapshot();
        let mut matches = COMPLETIONS.iter().copied()
            .filter(|candidate| candidate.starts_with(&prefix.bytes[..prefix.len]));
        let Some(candidate) = matches.next() else { return };
        if matches.next().is_none() {
            self.insert(&candidate[self.len..], reply);
        }
    }

    fn run(&self, facts: Facts, reply: &mut Reply) {
        let line = trim(&self.line[..self.len]);
        match line {
            b"font" if !self.overflow => {
                reply.ran = Some("font");
                reply.put(concat!(
                    "ΩЖяπ€ → ✓\r\n",
                    "Greek: Ελληνικά\r\n",
                    "Cyrillic: Привет, Україна\r\n",
                    "Latin: İstanbul, français, Español\r\n",
                    "Unsupported glyphs: 漢 😀\r\n",
                ).as_bytes());
                reply.put(b"Wide characters take two cells; no CJK glyphs or shaping yet.\r\n");
                return;
            }
            b"layout tr" if !self.overflow => {
                reply.ran = Some("layout_tr");
                reply.action = Action::Layout(KeyLayout::TurkishQ);
                reply.put(b"keyboard layout: Turkish Q\r\n");
                return;
            }
            b"layout us" if !self.overflow => {
                reply.ran = Some("layout_us");
                reply.action = Action::Layout(KeyLayout::Us);
                reply.put(b"keyboard layout: US\r\n");
                return;
            }
            b"layout de" if !self.overflow => {
                reply.ran = Some("layout_de");
                reply.action = Action::Layout(KeyLayout::German);
                reply.put(b"keyboard layout: German\r\n");
                return;
            }
            _ => {}
        }
        let command = if self.overflow { Command::TooLong } else { Command::parse(line) };
        reply.ran = Some(name(command));
        match command {
            Command::Empty => {}
            Command::Help => reply.put(
                b"commands:\r\n  help about cpu pci mem status clear\r\n  layout tr | us | de, font\r\n  halt poweroff reboot\r\n  keys: arrows/Home/End, Delete, Backspace, Tab completes\r\n  Up/Down recalls, Ctrl-C cancels, Ctrl-L clears\r\n",
            ),
            Command::About => reply.put(
                b"WolfOS: an independent Rust kernel for x86-64.\r\nThis terminal runs in the kernel on the boot CPU;\r\nno user programs, files or network yet.\r\n",
            ),
            Command::Cpu => {
                reply.put(b"processors\r\n");
                reply.field(b"online", facts.cpus as u64);
            }
            Command::Pci => {
                reply.put(b"PCI functions at boot\r\n");
                reply.field(b"devices", facts.pci_devices as u64);
                reply.field(b"displays", facts.pci_displays as u64);
                reply.field(b"network", facts.pci_networks as u64);
                reply.field(b"storage", facts.pci_storage as u64);
            }
            Command::Memory => memory(&facts, reply),
            Command::Status => {
                reply.put(b"status\r\n");
                reply.field(b"cpus", facts.cpus as u64);
                reply.put(b"  display: ");
                reply.number(facts.width);
                reply.put(b"x");
                reply.number(facts.height);
                reply.put(b"\r\n");
                reply.field(b"pci devices", facts.pci_devices as u64);
                memory(&facts, reply);
            }
            Command::Clear => reply.put(b"\x1b[2J\x1b[H"),
            Command::Halt => {
                reply.action = Action::Halt;
                reply.put(b"halting the boot CPU. Goodbye.\r\n");
            }
            Command::Poweroff | Command::Reboot if !facts.power_plan => {
                reply.put(b"no ACPI power plan from the firmware\r\n");
            }
            Command::Poweroff => {
                reply.action = Action::Poweroff;
                reply.put(b"powering off...\r\n");
            }
            Command::Reboot => {
                reply.action = Action::Reboot;
                reply.put(b"rebooting...\r\n");
            }
            Command::Unknown => {
                reply.put(b"unknown command: ");
                reply.put(printable(line));
                reply.put(b"\r\ntype help for the list\r\n");
            }
            Command::TooLong => reply.put(b"line too long: at most 64 bytes\r\n"),
        }
    }
}

fn memory(facts: &Facts, reply: &mut Reply) {
    let usable = facts.total_frames.saturating_sub(facts.metadata_frames);
    let free = usable.saturating_sub(facts.allocated_frames);
    reply.put(b"memory (4 KiB frames)\r\n");
    reply.field(b"total", facts.total_frames as u64);
    reply.field(b"allocated", facts.allocated_frames as u64);
    reply.put(b"  free: ");
    reply.number(free as u64);
    reply.put(b" (");
    reply.number(free as u64 / 256);
    reply.put(b" MiB)\r\n");
}

/// The command's name for the boot log.
pub const fn name(command: Command) -> &'static str {
    match command {
        Command::Empty => "empty",
        Command::Help => "help",
        Command::About => "about",
        Command::Cpu => "cpu",
        Command::Pci => "pci",
        Command::Memory => "mem",
        Command::Status => "status",
        Command::Clear => "clear",
        Command::Halt => "halt",
        Command::Poweroff => "poweroff",
        Command::Reboot => "reboot",
        Command::Unknown => "unknown",
        Command::TooLong => "too_long",
    }
}

fn trim(mut line: &[u8]) -> &[u8] {
    while let [b' ', rest @ ..] = line {
        line = rest;
    }
    while let [rest @ .., b' '] = line {
        line = rest;
    }
    line
}

/// The line as typed, if it is valid UTF-8 (it came from the keymap);
/// otherwise a placeholder, never raw bytes back to the terminal.
fn printable(line: &[u8]) -> &[u8] {
    if core::str::from_utf8(line).is_ok() { line } else { b"?" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            cpus: 4,
            width: 1280,
            height: 800,
            pci_devices: 7,
            pci_displays: 1,
            pci_networks: 1,
            pci_storage: 2,
            total_frames: 131_072,
            metadata_frames: 4,
            allocated_frames: 1_020,
            power_plan: true,
        }
    }

    fn typed(shell: &mut Shell, text: &[u8]) -> Reply {
        let mut last = Reply::new();
        for &byte in text {
            last = shell.input(&[byte], facts);
        }
        last
    }

    fn text(reply: &Reply) -> &str {
        core::str::from_utf8(reply.as_bytes()).unwrap()
    }

    #[test]
    fn start_shows_the_banner_and_a_prompt() {
        let reply = Shell::new().start();
        assert!(reply.as_bytes().starts_with(BANNER));
        assert!(reply.as_bytes().ends_with(PROMPT));
        assert_eq!((reply.ran, reply.action), (None, Action::None));
    }

    #[test]
    fn typed_text_is_echoed_and_kept() {
        let mut shell = Shell::new();
        assert_eq!(shell.input(b"h", facts).as_bytes(), b"h");
        assert_eq!(shell.input("ş".as_bytes(), facts).as_bytes(), "ş".as_bytes());
        assert_eq!(shell.line(), "hş".as_bytes());
    }

    #[test]
    fn backspace_removes_a_whole_character_and_nothing_past_the_start() {
        let mut shell = Shell::new();
        shell.input("aİ".as_bytes(), facts);
        assert_eq!(shell.input(b"\x7f", facts).as_bytes(), b"\x08 \x08");
        assert_eq!(shell.line(), b"a");
        shell.input(b"\x7f", facts);
        assert_eq!(shell.input(b"\x7f", facts).as_bytes(), b"");
        assert_eq!(shell.line(), b"");
    }

    #[test]
    fn enter_runs_the_command_and_prompts_again() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"mem\r");
        assert_eq!(reply.ran, Some("mem"));
        let out = text(&reply);
        assert!(out.starts_with("\r\nmemory (4 KiB frames)\r\n"), "{out}");
        assert!(out.contains("  total: 131072\r\n"));
        assert!(out.contains("  allocated: 1020\r\n"));
        assert!(out.contains("  free: 130048 (508 MiB)\r\n"), "{out}");
        assert!(reply.as_bytes().ends_with(PROMPT));
        assert_eq!(shell.line(), b"");
    }

    #[test]
    fn facts_are_read_only_when_a_command_runs() {
        let mut shell = Shell::new();
        let mut reads = 0;
        shell.input(b"cpu", || {
            reads += 1;
            facts()
        });
        assert_eq!(reads, 0);
        let reply = shell.input(b"\r", || {
            reads += 1;
            facts()
        });
        assert_eq!(reads, 1);
        assert!(text(&reply).contains("  online: 4\r\n"));
    }

    #[test]
    fn font_diagnostic_is_utf8_and_has_no_system_action() {
        let mut shell = Shell::new();
        let reply = shell.input(b"fo\t\r", facts);
        assert_eq!((reply.ran, reply.action), (Some("font"), Action::None));
        assert!(text(&reply).contains("ΩЖяπ€ → ✓\r\n"));
        assert!(text(&reply).contains("Ελληνικά"));
        assert!(text(&reply).contains("Привет, Україна"));
        assert!(text(&reply).contains("Unsupported glyphs: 漢 😀"));
        assert!(!reply.truncated());
    }

    #[test]
    fn every_console_command_has_terminal_output() {
        for (line, ran) in [
            ("help", "help"),
            ("about", "about"),
            ("cpu", "cpu"),
            ("pci", "pci"),
            ("mem", "mem"),
            ("status", "status"),
        ] {
            let mut shell = Shell::new();
            let reply = typed(&mut shell, format!("{line}\r").as_bytes());
            assert_eq!(reply.ran, Some(ran));
            assert_eq!(reply.action, Action::None);
            assert!(reply.as_bytes().len() > 2 + PROMPT.len() + 10, "{line}");
            assert!(!reply.truncated());
        }
        let mut shell = Shell::new();
        let status = typed(&mut shell, b"status\r");
        assert!(text(&status).contains("  display: 1280x800\r\n"));
        assert!(text(&status).contains("  pci devices: 7\r\n"));
    }

    #[test]
    fn clear_and_ctrl_l_clear_the_screen() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"clear\r");
        assert_eq!(reply.ran, Some("clear"));
        assert!(text(&reply).contains("\x1b[2J\x1b[H"));
        shell.input(b"pc", facts);
        let reply = shell.input(b"\x0c", facts);
        assert_eq!(reply.ran, None);
        assert!(reply.as_bytes().starts_with(b"\x1b[2J\x1b[H"));
        assert!(reply.as_bytes().ends_with(b"pc"));
        assert_eq!(shell.line(), b"pc");
    }

    #[test]
    fn power_commands_are_actions_for_the_kernel() {
        for (line, action) in [("halt", Action::Halt), ("poweroff", Action::Poweroff), ("reboot", Action::Reboot)] {
            let mut shell = Shell::new();
            let reply = typed(&mut shell, format!("{line}\r").as_bytes());
            assert_eq!((reply.ran, reply.action), (Some(line), action));
        }
        // No prompt after halting: nothing will read it.
        let mut shell = Shell::new();
        assert!(!typed(&mut shell, b"halt\r").as_bytes().ends_with(PROMPT));
        // Without a firmware power plan nothing is attempted.
        for line in [b"poweroff\r".as_slice(), b"reboot\r"] {
            let mut shell = Shell::new();
            let mut reply = Reply::new();
            for &byte in line {
                reply = shell.input(&[byte], || Facts { power_plan: false, ..facts() });
            }
            assert_eq!(reply.action, Action::None);
            assert!(text(&reply).contains("no ACPI power plan"));
        }
    }

    #[test]
    fn layout_switches_and_near_misses_do_not() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"layout us\r");
        assert_eq!((reply.ran, reply.action), (Some("layout_us"), Action::Layout(KeyLayout::Us)));
        let reply = typed(&mut shell, b"  layout tr \r");
        assert_eq!(reply.action, Action::Layout(KeyLayout::TurkishQ));
        let reply = typed(&mut shell, b"layout de\r");
        assert_eq!((reply.ran, reply.action), (Some("layout_de"), Action::Layout(KeyLayout::German)));
        assert!(reply.as_bytes().windows(25).any(|w| w == b"keyboard layout: German\r\n"));
        for line in [b"layout\r".as_slice(), b"layout fr\r", b"Layout us\r"] {
            let mut shell = Shell::new();
            let reply = typed(&mut shell, line);
            assert_eq!((reply.ran, reply.action), (Some("unknown"), Action::None));
        }
    }

    #[test]
    fn exact_names_only_and_unknown_lines_are_quoted() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, "çıkış\r".as_bytes());
        assert_eq!(reply.ran, Some("unknown"));
        assert!(text(&reply).contains("unknown command: çıkış\r\n"));
        for line in [b"HELP\r".as_slice(), b"helpx\r", b"reboot now\r"] {
            let mut shell = Shell::new();
            let reply = typed(&mut shell, line);
            assert_eq!((reply.ran, reply.action), (Some("unknown"), Action::None));
        }
        let mut shell = Shell::new();
        assert_eq!(typed(&mut shell, b"\r").ran, Some("empty"));
    }

    #[test]
    fn an_overlong_line_never_runs_a_command() {
        let mut shell = Shell::new();
        let mut line = b"reboot".to_vec();
        line.resize(LINE + 5, b' ');
        line.push(b'\r');
        let reply = typed(&mut shell, &line);
        assert_eq!((reply.ran, reply.action), (Some("too_long"), Action::None));
        // The next line is fresh.
        assert_eq!(typed(&mut shell, b"cpu\r").ran, Some("cpu"));
    }

    #[test]
    fn escape_sequences_and_ctrl_c_never_reach_the_line() {
        let mut shell = Shell::new();
        assert_eq!(shell.input(b"\x1b[A", facts).as_bytes(), b"");
        assert_eq!(shell.input(b"\x1bOP", facts).as_bytes(), b"");
        assert_eq!(shell.input(b"\x1b[3~", facts).as_bytes(), b"");
        shell.input(b"he", facts);
        assert_eq!(shell.line(), b"he");
        let reply = shell.input(b"\x03", facts);
        assert!(reply.as_bytes().starts_with(b"^C\r\n"));
        assert_eq!(shell.line(), b"");
        assert_eq!(reply.ran, None);
    }

    #[test]
    fn bytes_after_enter_wait_for_the_next_call() {
        let mut shell = Shell::new();
        let reply = shell.input(b"cpu\rpci", facts);
        assert_eq!(reply.ran, Some("cpu"));
        assert_eq!(shell.line(), b"");
    }

    #[test]
    fn middle_insert_delete_and_enter_preserve_the_command() {
        let mut shell = Shell::new();
        shell.input(b"cpx", facts);
        assert_eq!(shell.input(b"\x1b[D", facts).as_bytes(), b"\x1b[1D");
        let deleted = shell.input(b"\x1b[3~", facts);
        assert!(deleted.as_bytes().ends_with(b"cp\x1b[K"));
        assert_eq!(shell.line(), b"cp");
        shell.input(b"u", facts);
        assert_eq!(shell.line(), b"cpu");
        assert_eq!(shell.input(b"\r", facts).ran, Some("cpu"));
    }

    #[test]
    fn utf8_cursor_moves_in_cells_not_bytes() {
        let mut shell = Shell::new();
        shell.input("aşİz".as_bytes(), facts);
        assert_eq!(shell.input(b"\x1b[D", facts).as_bytes(), b"\x1b[1D");
        assert_eq!(shell.input(b"\x1b[D", facts).as_bytes(), b"\x1b[1D");
        assert_eq!(shell.cursor, 3);
        shell.input(b"\x1b[3~", facts);
        assert_eq!(shell.line(), "aşz".as_bytes());
        assert_eq!(shell.cursor, 3);
        let reply = shell.input(b"x", facts);
        assert!(reply.as_bytes().ends_with("aşxz\x1b[K\x1b[1D".as_bytes()));
        shell.input(b"\x7f", facts);
        shell.input(b"\x7f", facts);
        assert_eq!(shell.line(), b"az");
        assert_eq!(shell.cursor, 1);
    }

    #[test]
    fn home_end_control_edits_and_boundaries() {
        let mut shell = Shell::new();
        shell.input(b"ab", facts);
        assert_eq!(shell.input(b"\x1b[H", facts).as_bytes(), b"\x1b[2D");
        assert!(shell.input(b"\x1b[D\x7f", facts).as_bytes().is_empty());
        shell.input(b"c", facts);
        assert_eq!(shell.line(), b"cab");
        shell.input(b"\x05", facts);
        assert_eq!(shell.cursor, 3);
        assert!(shell.input(b"\x1b[C\x1b[3~", facts).as_bytes().is_empty());
        shell.input(b"\x01\x1b[C\x0b", facts);
        assert_eq!(shell.line(), b"c");
        shell.input(b"abc", facts);
        shell.input(b"\x1b[D\x1b[D\x15", facts);
        assert_eq!(shell.line(), b"bc");
        assert_eq!(shell.cursor, 0);
        shell.input(b"\x1bOF", facts);
        assert_eq!(shell.cursor, 2);
    }

    #[test]
    fn enter_from_middle_moves_to_end_and_runs_exact_text() {
        let mut shell = Shell::new();
        shell.input(b"mem\x1b[H", facts);
        let reply = shell.input(b"\r", facts);
        assert!(reply.as_bytes().starts_with(b"\x1b[3C\r\n"));
        assert_eq!(reply.ran, Some("mem"));
    }

    #[test]
    fn clear_redraws_and_keeps_the_editing_cursor() {
        let mut shell = Shell::new();
        shell.input(b"cpu\x1b[D", facts);
        let reply = shell.input(b"\x0c", facts);
        assert!(reply.as_bytes().starts_with(b"\x1b[2J\x1b[H"));
        assert!(reply.as_bytes().ends_with(b"cpu\x1b[1D"));
        assert_eq!(shell.cursor, 2);
    }

    #[test]
    fn history_navigation_and_draft_restore_never_execute() {
        let mut shell = Shell::new();
        shell.input(b"mem\r", facts);
        shell.input(b"cpu\r", facts);
        shell.input(b"pci\x1b[D", facts);
        let reply = shell.input(b"\x1b[A", || panic!("history must not read facts"));
        assert_eq!(reply.ran, None);
        assert_eq!(reply.action, Action::None);
        assert_eq!(shell.line(), b"cpu");
        shell.input(b"\x1b[A", facts);
        assert_eq!(shell.line(), b"mem");
        assert!(shell.input(b"\x1b[A", facts).as_bytes().is_empty());
        shell.input(b"\x1b[B\x1b[B", facts);
        assert_eq!(shell.line(), b"pci");
        assert_eq!(shell.cursor, 2);
        assert_eq!(shell.input(b"\r", facts).ran, Some("pci"));
    }

    #[test]
    fn editing_a_recalled_command_does_not_change_the_record() {
        let mut shell = Shell::new();
        shell.input(b"cpu\r", facts);
        shell.input(b"\x10\x7f", facts);
        assert_eq!(shell.line(), b"cp");
        shell.input(b"\x0e\x10", facts);
        assert_eq!(shell.line(), b"cpu");
    }

    #[test]
    fn history_is_bounded_deduplicated_and_excludes_shutdown_commands() {
        let mut shell = Shell::new();
        for n in 0..HISTORY + 3 {
            shell.input(format!("cmd{n}\r").as_bytes(), facts);
        }
        assert_eq!(shell.history_count, HISTORY);
        for n in (3..HISTORY + 3).rev() {
            shell.input(b"\x1b[A", facts);
            assert_eq!(shell.line(), format!("cmd{n}").as_bytes());
        }
        assert!(shell.input(b"\x1b[A", facts).as_bytes().is_empty());
        shell.input(b"\x03", facts);
        shell.input(format!("cmd{}\r", HISTORY + 2).as_bytes(), facts);
        let next = shell.history_next;
        shell.input(b"  reboot \r", facts);
        shell.input(b"halt\r", facts);
        shell.input(b"poweroff\r", facts);
        shell.input(b"  \r", facts);
        assert_eq!(shell.history_next, next);
        shell.input(b"\x1b[A", facts);
        assert_eq!(shell.line(), format!("cmd{}", HISTORY + 2).as_bytes());
    }

    #[test]
    fn tab_completes_only_a_unique_prefix_and_never_executes() {
        let mut shell = Shell::new();
        shell.input(b"p", facts);
        assert_eq!(shell.input(b"\t", facts).as_bytes(), b"");
        shell.input(b"o", facts);
        let reply = shell.input(b"\t", || panic!("completion must not read facts"));
        assert_eq!(reply.action, Action::None);
        assert_eq!(reply.ran, None);
        assert_eq!(shell.line(), b"poweroff");
        shell.input(b"\x03lay", facts);
        assert!(shell.input(b"\t", facts).as_bytes().is_empty());
        shell.input(b"out t\t", facts);
        assert_eq!(shell.line(), b"layout tr");
        assert_eq!(shell.input(b"\r", facts).action, Action::Layout(KeyLayout::TurkishQ));
    }

    #[test]
    fn help_and_halt_prefix_is_ambiguous_and_never_executes() {
        let mut shell = Shell::new();
        shell.input(b"h", facts);
        let ambiguous = shell.input(b"\t", || panic!("completion must not read facts"));
        assert_eq!(ambiguous.as_bytes(), b"");
        assert_eq!((ambiguous.ran, ambiguous.action), (None, Action::None));
        assert_eq!(shell.line(), b"h");
        shell.input(b"e", facts);
        let unique = shell.input(b"\t", || panic!("completion must not read facts"));
        assert_eq!((unique.ran, unique.action), (None, Action::None));
        assert_eq!(shell.line(), b"help");
        assert_eq!(shell.input(b"\r", facts).ran, Some("help"));
    }

    #[test]
    fn malformed_and_partial_utf8_never_turn_into_power_commands() {
        for sequence in [b"poweroff\xff\r".as_slice(), b"reboot\xc2\r", b"halt\xe0\x80\x80\r"] {
            let mut shell = Shell::new();
            let reply = shell.input(sequence, || panic!("invalid input may not run"));
            assert_eq!(reply.action, Action::None);
            assert_eq!(reply.ran, Some("unknown"));
            assert!(text(&reply).contains("invalid UTF-8"));
            assert_eq!(shell.history_count, 0);
            assert_eq!(shell.input(b"cpu\r", facts).ran, Some("cpu"));
        }
    }

    #[test]
    fn utf8_is_committed_atomically_at_capacity() {
        let mut shell = Shell::new();
        shell.input(&[b'x'; LINE - 1], facts);
        assert!(shell.input(&[0xc5], facts).as_bytes().is_empty());
        assert!(shell.input(&[0x9f], facts).as_bytes().is_empty());
        assert_eq!(shell.line().len(), LINE - 1);
        assert_eq!(shell.input(b"\r", facts).ran, Some("too_long"));
        assert_eq!(shell.history_count, 0);
        shell.input(&[b'x'; LINE - 2], facts);
        shell.input("ş".as_bytes(), facts);
        assert_eq!(shell.line().len(), LINE);
        assert!(!shell.overflow);
        shell.input(b"\x7f", facts);
        assert_eq!(shell.line().len(), LINE - 2);
    }

    #[test]
    fn overlong_line_cannot_be_recovered_into_a_power_command_by_editing() {
        let mut shell = Shell::new();
        shell.input(b"reboot", facts);
        shell.input(&[b' '; LINE], facts);
        shell.input(b"\x1b[H\x0b\x1b[A\x7f", facts);
        let reply = shell.input(b"\r", facts);
        assert_eq!((reply.ran, reply.action), (Some("too_long"), Action::None));
        shell.input(b"\x1b[", facts);
        shell.input(b"\x03", facts);
        assert_eq!(shell.input(b"cpu\r", facts).ran, Some("cpu"));
    }

    #[test]
    fn fragmented_and_overlong_escape_sequences_are_bounded() {
        let mut shell = Shell::new();
        shell.input(b"cpu", facts);
        shell.input(b"\x1b", facts);
        shell.input(b"[", facts);
        assert_eq!(shell.input(b"D", facts).as_bytes(), b"\x1b[1D");
        shell.input(b"\x1b[11111111111111D", facts);
        assert_eq!(shell.cursor, 2);
        shell.input(b"\x1b[F", facts);
        assert_eq!(shell.cursor, 3);
    }

    #[test]
    fn output_is_bounded() {
        let mut reply = Reply::new();
        for _ in 0..OUTPUT {
            reply.put(b"xy");
        }
        assert!(reply.truncated());
        assert!(reply.as_bytes().len() <= OUTPUT);
    }
}
