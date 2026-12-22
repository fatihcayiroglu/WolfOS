//! WolfShell: the command line behind the desktop terminal (ADR-0328).
//!
//! The terminal window hands it the bytes a key produced (UTF-8 text,
//! Enter as `\r`, Backspace as DEL, escape sequences for the other keys);
//! it edits one line, echoes what the terminal must show, and on Enter runs
//! the line. Commands are the same exact names the COM1 console accepts
//! (`shell_command`), plus `layout tr`, `layout us`, `layout de` and the `font` diagnostic.
//! Anything it cannot do itself (halting, power, a layout change, opening a
//! file in WolfEditor) comes back as an [`Action`] for the kernel; the
//! machine's figures come from a [`Facts`] snapshot the kernel reads at that
//! moment. File commands (`pwd ls cd cat mkdir touch rm mv cp edit echo`,
//! ADR-0339) work on the desktop's volume through a [`Volume`], with a
//! working folder the shell keeps.
//!
//! Pure: no devices, no allocation, bounded output.

#[cfg(test)]
#[path = "shell_command.rs"]
mod shell_command;

#[cfg(not(test))]
use crate::shell_command;
use shell_command::Command;

#[cfg(test)]
#[path = "unicode_width.rs"]
mod unicode_width;
#[cfg(not(test))]
use crate::unicode_width;

/// Longest line the shell keeps, in bytes.
pub const LINE: usize = 64;
/// Most bytes one call can ask the terminal to show.
pub const OUTPUT: usize = 1024;
/// Bounded, volatile command history, newest first when recalled.
const HISTORY: usize = 16;
const COMPLETIONS: &[&[u8]] = &[
    b"help", b"about", b"cpu", b"pci", b"mem", b"status", b"clear",
    b"layout tr", b"layout us", b"layout de", b"font", b"halt", b"poweroff", b"reboot",
    b"pwd", b"ls", b"cd", b"cat", b"mkdir", b"touch", b"rm", b"mv", b"cp", b"edit", b"echo",
    b"run",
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
    /// Open `Shell::edit_path` in WolfEditor.
    Edit,
    /// Switch the terminal's keyboard layout.
    Layout(KeyLayout),
    /// Start `Shell::program_name` in Ring 3, then show
    /// [`Shell::finish_run`]; the prompt waits until then.
    Run,
}

/// Program output the shell keeps from one run.
pub const RUN_OUTPUT: usize = 256;

/// How a Ring 3 program run ended (ADR-0340).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunEnd {
    /// The program exited with this status.
    Exited(u32),
    /// The CPU raised this exception while the program ran.
    Fault { vector: u8, rip: u64 },
    /// It used up its system-call budget.
    Budget,
    /// A trap frame that was not the program's.
    BadFrame,
    /// It never started.
    Refused(&'static str),
}

/// One finished run, as the kernel hands it to the shell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ran {
    pub pid: u64,
    pub end: RunEnd,
    pub output: [u8; RUN_OUTPUT],
    pub len: usize,
    pub truncated: bool,
    pub syscalls: u32,
    /// Frames the run used, all returned to the allocator.
    pub frames: usize,
}

impl Ran {
    pub const fn refused(why: &'static str) -> Self {
        Self {
            pid: 0, end: RunEnd::Refused(why), output: [0; RUN_OUTPUT], len: 0,
            truncated: false, syscalls: 0, frames: 0,
        }
    }
}

/// The programs `run` can start: name and a few words about it.
pub type Programs = &'static [(&'static str, &'static str)];

/// Starts the named program and waits for it to end.
pub type Runner = fn(&str) -> Ran;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyLayout {
    Us,
    TurkishQ,
    /// German QWERTZ.
    German,
}

/// The longest path the shell builds, in bytes.
pub const PATH: usize = 128;
/// The most of a file `cat` shows; a larger one is for WolfEditor.
pub const CAT_BYTES: usize = 768;

/// The desktop's volume, as the file commands use it. Paths have no
/// leading `/`; the root is `""`. A refusal is named in a few bytes.
pub trait Volume {
    /// Each entry of the folder `path`, folders first: name, whether it
    /// is a folder, and its size in bytes.
    fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool, u64)) -> Result<(), &'static [u8]>;
    /// `Some(true)` for a folder, `Some(false)` for a file.
    fn kind(&mut self, path: &str) -> Option<bool>;
    fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, &'static [u8]>;
    /// Create or replace the file `path` with `data`.
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), &'static [u8]>;
    fn make_folder(&mut self, path: &str) -> Result<(), &'static [u8]>;
    fn remove(&mut self, path: &str) -> Result<(), &'static [u8]>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]>;
    fn copy(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]>;
}

/// No volume: every file command says so. The desk always has one; tests
/// of the line editor run without.
#[cfg(test)]
pub struct NoVolume;

#[cfg(test)]
impl Volume for NoVolume {
    fn list(&mut self, _: &str, _: &mut dyn FnMut(&str, bool, u64)) -> Result<(), &'static [u8]> {
        Err(b"no_volume")
    }
    fn kind(&mut self, _: &str) -> Option<bool> {
        None
    }
    fn read(&mut self, _: &str, _: &mut [u8]) -> Result<usize, &'static [u8]> {
        Err(b"no_volume")
    }
    fn write(&mut self, _: &str, _: &[u8]) -> Result<(), &'static [u8]> {
        Err(b"no_volume")
    }
    fn make_folder(&mut self, _: &str) -> Result<(), &'static [u8]> {
        Err(b"no_volume")
    }
    fn remove(&mut self, _: &str) -> Result<(), &'static [u8]> {
        Err(b"no_volume")
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<(), &'static [u8]> {
        Err(b"no_volume")
    }
    fn copy(&mut self, _: &str, _: &str) -> Result<(), &'static [u8]> {
        Err(b"no_volume")
    }
}

/// A path the shell built.
#[derive(Clone, Copy)]
struct Path {
    bytes: [u8; PATH],
    len: usize,
}

impl Path {
    const ROOT: Self = Self { bytes: [0; PATH], len: 0 };

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    /// The last part: what a file is called.
    fn name(&self) -> &str {
        let s = self.as_str();
        s.rsplit('/').next().unwrap_or(s)
    }

    /// `self/name`, if it fits.
    fn join(&self, name: &str) -> Option<Self> {
        let mut out = *self;
        if out.len > 0 {
            *out.bytes.get_mut(out.len)? = b'/';
            out.len += 1;
        }
        out.bytes.get_mut(out.len..out.len + name.len())?.copy_from_slice(name.as_bytes());
        out.len += name.len();
        Some(out)
    }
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

    fn hex(&mut self, value: u64) {
        let mut digits = [0u8; 16];
        for (i, digit) in digits.iter_mut().enumerate() {
            let nibble = (value >> (60 - 4 * i)) & 0xf;
            *digit = b"0123456789abcdef"[nibble as usize];
        }
        self.put(b"0x");
        self.put(&digits);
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
    /// The working folder file commands start from.
    cwd: Path,
    /// The file `edit` asked WolfEditor to open.
    edit: Path,
    programs: Programs,
    /// The program `run` asked for, an index into `programs`.
    program: usize,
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
            cwd: Path::ROOT, edit: Path::ROOT, programs: &[], program: 0,
        }
    }

    /// The working folder, `/` for the root.
    #[cfg(test)]
    pub fn cwd(&self) -> &str {
        self.cwd.as_str()
    }

    /// The file the last `edit` named, for [`Action::Edit`].
    pub fn edit_path(&self) -> &str {
        self.edit.as_str()
    }

    /// The programs `run` lists and starts.
    pub fn set_programs(&mut self, programs: Programs) {
        self.programs = programs;
    }

    /// The program the last `run` named, for [`Action::Run`].
    pub fn program_name(&self) -> &'static str {
        self.programs.get(self.program).map_or("", |(name, _)| name)
    }

    /// The program's output, how it ended, then the prompt.
    pub fn finish_run(&mut self, ran: &Ran) -> Reply {
        let mut reply = Reply::new();
        let name = self.program_name().as_bytes();
        for byte in &ran.output[..ran.len.min(RUN_OUTPUT)] {
            match byte {
                b'\n' => reply.put(b"\r\n"),
                0x20..=0x7e => reply.put(&[*byte]),
                _ => reply.put(b"?"),
            }
        }
        if ran.len > 0 && ran.output[ran.len.min(RUN_OUTPUT) - 1] != b'\n' {
            reply.put(b"\r\n");
        }
        if ran.truncated {
            reply.put(b"(more output was cut)\r\n");
        }
        reply.put(b"[");
        reply.put(name);
        reply.put(b"] ");
        match ran.end {
            RunEnd::Refused(why) => {
                reply.put(b"could not start: ");
                reply.put(why.as_bytes());
                reply.put(b"\r\n");
                reply.put(PROMPT);
                return reply;
            }
            RunEnd::Exited(status) => {
                reply.put(b"exited with status ");
                reply.number(u64::from(status));
            }
            RunEnd::Fault { vector, rip } => {
                reply.put(b"stopped by a ");
                reply.put(exception(vector));
                reply.put(b" at ");
                reply.hex(rip);
            }
            RunEnd::Budget => reply.put(b"stopped: it used up its system calls"),
            RunEnd::BadFrame => reply.put(b"stopped: a trap frame was not its own"),
        }
        reply.put(b"\r\n  pid ");
        reply.number(ran.pid);
        reply.put(b", ");
        reply.number(u64::from(ran.syscalls));
        reply.put(b" system calls, ");
        reply.number(ran.frames as u64);
        reply.put(b" frames freed\r\n");
        reply.put(PROMPT);
        reply
    }

    /// `run` lists the programs; `run NAME` asks the desk to start one.
    fn program_command(&mut self, line: &[u8], reply: &mut Reply) -> bool {
        let rest = match line {
            b"run" => None,
            [b'r', b'u', b'n', b' ', rest @ ..] => Some(trim(rest)),
            _ => return false,
        };
        reply.ran = Some("run");
        match rest {
            None => {
                if self.programs.is_empty() {
                    reply.put(b"no programs\r\n");
                }
                for (name, about) in self.programs {
                    reply.put(b"  ");
                    reply.put(name.as_bytes());
                    for _ in name.len()..8 {
                        reply.put(b" ");
                    }
                    reply.put(about.as_bytes());
                    reply.put(b"\r\n");
                }
                reply.put(b"run NAME starts one in Ring 3\r\n");
            }
            Some(name) => match self.programs.iter().position(|(known, _)| known.as_bytes() == name) {
                Some(index) => {
                    self.program = index;
                    reply.action = Action::Run;
                }
                None => {
                    reply.put(b"no program named ");
                    reply.put(printable(name));
                    reply.put(b"; run lists them\r\n");
                }
            },
        }
        true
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

    /// Bytes a key produced. `facts` is read only if a command runs. File
    /// commands find no volume; see [`input_on`](Self::input_on).
    #[cfg(test)]
    pub fn input(&mut self, bytes: &[u8], facts: impl FnOnce() -> Facts) -> Reply {
        self.input_on(bytes, facts, &mut NoVolume)
    }

    /// Bytes a key produced, with file commands on `volume`. `facts` is
    /// read only if a command runs.
    pub fn input_on(&mut self, bytes: &[u8], facts: impl FnOnce() -> Facts, volume: &mut dyn Volume) -> Reply {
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
                        self.run(read.unwrap_or_default(), &mut reply, volume);
                    }
                    if !self.overflow && !self.invalid {
                        self.remember();
                    }
                    self.reset_line();
                    if !matches!(reply.action, Action::Halt | Action::Run) {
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

    /// The start of the character before the cursor, with the combining
    /// marks after it: one step for what shows as one letter.
    fn previous_boundary(&self) -> usize {
        let mut cut = self.cursor;
        loop {
            while cut > 0 {
                cut -= 1;
                if self.line[cut] & 0xc0 != 0x80 {
                    break;
                }
            }
            if cut == 0 || !self.mark_at(cut) {
                return cut;
            }
        }
    }

    /// The end of the character at the cursor, its combining marks included.
    fn next_boundary(&self) -> usize {
        let mut end = self.cursor;
        loop {
            if end < self.len {
                end += 1;
                while end < self.len && self.line[end] & 0xc0 == 0x80 {
                    end += 1;
                }
            }
            if end >= self.len || !self.mark_at(end) {
                return end;
            }
        }
    }

    /// Whether a combining mark starts at byte `at` of the line.
    fn mark_at(&self, at: usize) -> bool {
        let end = (at + 4).min(self.len);
        let text = match core::str::from_utf8(&self.line[at..end]) {
            Ok(text) => text,
            Err(error) => core::str::from_utf8(&self.line[at..at + error.valid_up_to()]).unwrap_or(""),
        };
        text.chars().next().is_some_and(unicode_width::is_combining)
    }

    fn cells(bytes: &[u8]) -> usize {
        // Cells as WolfTerminal counts them (ADR-0338): none for a
        // combining mark, two for a wide character. All editing positions
        // are code point boundaries.
        core::str::from_utf8(bytes).map_or(0, |text| text.chars().map(unicode_width::width).sum())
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

    /// `arg` from the working folder, or from the root when it starts with
    /// `/`; `.` and `..` are followed. `None` if it would not fit.
    fn resolve(&self, arg: &[u8]) -> Option<Path> {
        let mut out = if arg.starts_with(b"/") { Path::ROOT } else { self.cwd };
        for part in arg.split(|&b| b == b'/') {
            match part {
                b"" | b"." => {}
                b".." => out.len = out.bytes[..out.len].iter().rposition(|&b| b == b'/').unwrap_or(0),
                _ => out = out.join(core::str::from_utf8(part).ok()?)?,
            }
        }
        Some(out)
    }

    /// A file command, if `line` is one: run it on `volume` and say true.
    fn file_command(&mut self, line: &[u8], reply: &mut Reply, volume: &mut dyn Volume) -> bool {
        let (word, rest) = match line.iter().position(|&b| b == b' ') {
            Some(at) => (&line[..at], trim(&line[at + 1..])),
            None => (line, &b""[..]),
        };
        let name = match word {
            b"pwd" | b"ls" | b"cd" | b"cat" | b"mkdir" | b"touch" | b"rm" | b"mv" | b"cp" | b"edit" | b"echo" => word,
            _ => return false,
        };
        reply.ran = Some(match name {
            b"pwd" => "pwd",
            b"ls" => "ls",
            b"cd" => "cd",
            b"cat" => "cat",
            b"mkdir" => "mkdir",
            b"touch" => "touch",
            b"rm" => "rm",
            b"mv" => "mv",
            b"cp" => "cp",
            b"edit" => "edit",
            _ => "echo",
        });
        let mut args = rest.split(|&b| b == b' ').filter(|a| !a.is_empty());
        let (first, second, more) = (args.next(), args.next(), args.next().is_some());
        let refused = |reply: &mut Reply, why: &[u8]| {
            reply.put(name);
            reply.put(b": ");
            reply.put(why);
            reply.put(b"\r\n");
        };
        let path = |shell: &Self, arg: Option<&[u8]>| arg.and_then(|a| shell.resolve(a));
        match name {
            b"pwd" => {
                reply.put(b"/");
                reply.put(self.cwd.as_str().as_bytes());
                reply.put(b"\r\n");
            }
            b"echo" => {
                // `echo text > file` writes the text and a newline.
                match rest.windows(3).position(|w| w == b" > ") {
                    Some(at) => {
                        let (text, target) = (&rest[..at], trim(&rest[at + 3..]));
                        let mut data = [0u8; LINE];
                        data[..text.len()].copy_from_slice(text);
                        data[text.len()] = b'\n';
                        let done = match self.resolve(target) {
                            Some(p) if !target.is_empty() && volume.kind(p.as_str()) != Some(true) => {
                                volume.write(p.as_str(), &data[..text.len() + 1])
                            }
                            Some(_) if !target.is_empty() => Err(b"is_a_folder".as_slice()),
                            _ => Err(b"no file named".as_slice()),
                        };
                        if let Err(why) = done {
                            refused(reply, why);
                        }
                    }
                    None => {
                        reply.put(rest);
                        reply.put(b"\r\n");
                    }
                }
            }
            b"ls" => {
                let Some(p) = (if first.is_some() { path(self, first) } else { Some(self.cwd) }) else {
                    refused(reply, b"path too long");
                    return true;
                };
                let mut shown = 0;
                let done = volume.list(p.as_str(), &mut |entry, folder, bytes| {
                    shown += 1;
                    reply.put(b"  ");
                    reply.put(entry.as_bytes());
                    if folder {
                        reply.put(b"/");
                    } else {
                        reply.put(b"  ");
                        reply.number(bytes);
                        reply.put(b" B");
                    }
                    reply.put(b"\r\n");
                });
                match done {
                    Err(why) => refused(reply, why),
                    Ok(()) if shown == 0 => reply.put(b"  (empty)\r\n"),
                    Ok(()) => {}
                }
            }
            b"cd" => {
                let target = if first.is_some() { path(self, first) } else { Some(Path::ROOT) };
                match target {
                    Some(p) if p.len == 0 || volume.kind(p.as_str()) == Some(true) => self.cwd = p,
                    Some(p) if volume.kind(p.as_str()) == Some(false) => refused(reply, b"not_a_folder"),
                    Some(_) => refused(reply, b"not_found"),
                    None => refused(reply, b"path too long"),
                }
            }
            _ if first.is_none() => refused(reply, b"needs a name"),
            b"cat" | b"mkdir" | b"touch" | b"rm" | b"edit" if second.is_some() => refused(reply, b"takes one name"),
            b"mv" | b"cp" if second.is_none() || more => refused(reply, b"takes two names"),
            _ => {
                let Some(p) = path(self, first) else {
                    refused(reply, b"path too long");
                    return true;
                };
                let done = match name {
                    b"cat" => {
                        let mut text = [0u8; CAT_BYTES];
                        match volume.read(p.as_str(), &mut text) {
                            Ok(n) => {
                                for line in text[..n].split_inclusive(|&b| b == b'\n') {
                                    match line.strip_suffix(b"\n") {
                                        Some(line) => {
                                            reply.put(line);
                                            reply.put(b"\r\n");
                                        }
                                        None => {
                                            reply.put(line);
                                            reply.put(b"\r\n");
                                        }
                                    }
                                }
                                Ok(())
                            }
                            Err(b"too_large") => Err(b"too large to show; edit opens it".as_slice()),
                            Err(why) => Err(why),
                        }
                    }
                    b"mkdir" => volume.make_folder(p.as_str()),
                    b"touch" => match volume.kind(p.as_str()) {
                        Some(_) => Ok(()),
                        None => volume.write(p.as_str(), b""),
                    },
                    b"rm" if p.len == 0 => Err(b"not the root".as_slice()),
                    b"rm" => volume.remove(p.as_str()),
                    b"edit" => match volume.kind(p.as_str()) {
                        Some(true) => Err(b"is_a_folder".as_slice()),
                        _ => {
                            // A new name opens empty; saving creates it.
                            self.edit = p;
                            reply.action = Action::Edit;
                            Ok(())
                        }
                    },
                    _ => {
                        // mv and cp: into a folder keeps the name.
                        let Some(mut to) = path(self, second) else {
                            refused(reply, b"path too long");
                            return true;
                        };
                        if volume.kind(to.as_str()) == Some(true) {
                            match to.join(p.name()) {
                                Some(inside) => to = inside,
                                None => {
                                    refused(reply, b"path too long");
                                    return true;
                                }
                            }
                        }
                        if name == b"mv" {
                            volume.rename(p.as_str(), to.as_str())
                        } else {
                            volume.copy(p.as_str(), to.as_str())
                        }
                    }
                };
                if let Err(why) = done {
                    refused(reply, why);
                }
            }
        }
        true
    }

    fn run(&mut self, facts: Facts, reply: &mut Reply, volume: &mut dyn Volume) {
        if !self.overflow {
            let mut copy = [0u8; LINE];
            let line = trim(&self.line[..self.len]);
            let n = line.len();
            copy[..n].copy_from_slice(line);
            if self.file_command(&copy[..n], reply, volume)
                || self.program_command(&copy[..n], reply)
            {
                return;
            }
        }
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
                b"commands:\r\n  help about cpu pci mem status clear\r\n  layout tr | us | de, font\r\n  files: pwd ls cd cat mkdir touch rm mv cp edit echo\r\n  programs: run, run NAME\r\n  halt poweroff reboot\r\n  keys: arrows/Home/End, Delete, Backspace, Tab completes\r\n  Up/Down recalls, Ctrl-C cancels, Ctrl-L clears\r\n",
            ),
            Command::About => reply.put(
                b"WolfOS: an independent Rust kernel for x86-64.\r\nThis terminal runs in the kernel on the boot CPU;\r\nrun starts built-in programs in Ring 3. Files live\r\non a RAM disk; no network yet.\r\n",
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
/// The exception a CPL3 fault raised, for `finish_run`.
fn exception(vector: u8) -> &'static [u8] {
    match vector {
        0 => b"divide error",
        6 => b"invalid opcode",
        13 => b"general protection fault",
        14 => b"page fault",
        _ => b"CPU exception",
    }
}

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

    /// A volume in memory: paths with no leading `/`; `None` is a folder.
    struct Mem(Vec<(String, Option<Vec<u8>>)>);

    impl Mem {
        fn seeded() -> Self {
            Self(vec![
                ("docs".into(), None),
                ("docs/readme.txt".into(), Some(b"line one\nline two\n".to_vec())),
                ("hello.txt".into(), Some(b"hi".to_vec())),
            ])
        }
        fn get(&self, path: &str) -> Option<&Option<Vec<u8>>> {
            self.0.iter().find(|(p, _)| p == path).map(|(_, d)| d)
        }
        fn parent_ok(&self, path: &str) -> bool {
            match path.rsplit_once('/') {
                Some((parent, _)) => self.get(parent).is_some_and(|d| d.is_none()),
                None => true,
            }
        }
    }

    impl Volume for Mem {
        fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool, u64)) -> Result<(), &'static [u8]> {
            if !path.is_empty() && self.get(path) != Some(&None) {
                return Err(b"not_found");
            }
            let mut entries: Vec<_> = self.0.iter().filter(|(p, _)| {
                let parent = p.rsplit_once('/').map_or("", |(a, _)| a);
                parent == path
            }).collect();
            entries.sort_by_key(|(p, d)| (d.is_some(), p.clone()));
            for (p, d) in entries {
                each(p.rsplit('/').next().unwrap(), d.is_none(), d.as_ref().map_or(0, |d| d.len() as u64));
            }
            Ok(())
        }
        fn kind(&mut self, path: &str) -> Option<bool> {
            self.get(path).map(|d| d.is_none())
        }
        fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, &'static [u8]> {
            match self.get(path) {
                Some(Some(d)) if d.len() > out.len() => Err(b"too_large"),
                Some(Some(d)) => {
                    out[..d.len()].copy_from_slice(d);
                    Ok(d.len())
                }
                Some(None) => Err(b"is_a_folder"),
                None => Err(b"not_found"),
            }
        }
        fn write(&mut self, path: &str, data: &[u8]) -> Result<(), &'static [u8]> {
            if !self.parent_ok(path) {
                return Err(b"not_found");
            }
            self.0.retain(|(p, _)| p != path);
            self.0.push((path.into(), Some(data.to_vec())));
            Ok(())
        }
        fn make_folder(&mut self, path: &str) -> Result<(), &'static [u8]> {
            if self.get(path).is_some() {
                return Err(b"exists");
            }
            self.0.push((path.into(), None));
            Ok(())
        }
        fn remove(&mut self, path: &str) -> Result<(), &'static [u8]> {
            if self.0.iter().any(|(p, _)| p.starts_with(&format!("{path}/"))) {
                return Err(b"not_empty");
            }
            let before = self.0.len();
            self.0.retain(|(p, _)| p != path);
            if self.0.len() == before { Err(b"not_found") } else { Ok(()) }
        }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]> {
            let data = self.get(from).cloned().ok_or(b"not_found".as_slice())?;
            self.0.retain(|(p, _)| p != from);
            self.0.push((to.into(), data));
            Ok(())
        }
        fn copy(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]> {
            match self.get(from).cloned() {
                Some(Some(d)) => self.write(to, &d),
                Some(None) => Err(b"is_a_folder"),
                None => Err(b"not_found"),
            }
        }
    }

    fn run_on(shell: &mut Shell, mem: &mut Mem, line: &str) -> (String, Option<&'static str>, Action) {
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\r');
        let reply = shell.input_on(&bytes, facts, mem);
        let text = String::from_utf8(reply.as_bytes().to_vec()).unwrap();
        // What the command printed: after the echoed line, before the prompt.
        let out = text.split_once("\r\n").map_or("", |(_, rest)| rest);
        let out = out.strip_suffix(core::str::from_utf8(PROMPT).unwrap()).unwrap_or(out).to_string();
        (out, reply.ran, reply.action)
    }

    #[test]
    fn file_commands_list_walk_and_read_the_volume() {
        let (mut shell, mut mem) = (Shell::new(), Mem::seeded());
        assert_eq!(run_on(&mut shell, &mut mem, "pwd").0, "/\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "ls"), ("  docs/\r\n  hello.txt  2 B\r\n".into(), Some("ls"), Action::None));
        assert_eq!(run_on(&mut shell, &mut mem, "cd docs").0, "");
        assert_eq!(shell.cwd(), "docs");
        assert_eq!(run_on(&mut shell, &mut mem, "pwd").0, "/docs\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "cat readme.txt").0, "line one\r\nline two\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "cat ../hello.txt").0, "hi\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "ls /").0, "  docs/\r\n  hello.txt  2 B\r\n");
        // cd .. and cd alone go up and home; cd into a file or nothing fails.
        run_on(&mut shell, &mut mem, "cd ..");
        assert_eq!(shell.cwd(), "");
        assert_eq!(run_on(&mut shell, &mut mem, "cd hello.txt").0, "cd: not_a_folder\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "cd nowhere").0, "cd: not_found\r\n");
        run_on(&mut shell, &mut mem, "cd /docs/./");
        assert_eq!(shell.cwd(), "docs");
        run_on(&mut shell, &mut mem, "cd");
        assert_eq!(shell.cwd(), "");
        assert_eq!(run_on(&mut shell, &mut mem, "cat docs").0, "cat: is_a_folder\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "cat").0, "cat: needs a name\r\n");
        // A file larger than cat shows is for WolfEditor.
        mem.write("big.txt", &[b'x'; CAT_BYTES + 1]).unwrap();
        assert_eq!(run_on(&mut shell, &mut mem, "cat big.txt").0, "cat: too large to show; edit opens it\r\n");
        // Without a volume every file command says so.
        let reply = Shell::new().input(b"ls\r", facts);
        assert!(String::from_utf8_lossy(reply.as_bytes()).contains("ls: no_volume"));
    }

    #[test]
    fn file_commands_make_move_copy_remove_write_and_edit() {
        let (mut shell, mut mem) = (Shell::new(), Mem::seeded());
        assert_eq!(run_on(&mut shell, &mut mem, "mkdir notes").0, "");
        assert_eq!(run_on(&mut shell, &mut mem, "mkdir notes").0, "mkdir: exists\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "touch notes/a.txt").0, "");
        assert_eq!(mem.get("notes/a.txt"), Some(&Some(vec![])));
        assert_eq!(run_on(&mut shell, &mut mem, "echo hello wolf > notes/a.txt").0, "");
        assert_eq!(mem.get("notes/a.txt"), Some(&Some(b"hello wolf\n".to_vec())));
        assert_eq!(run_on(&mut shell, &mut mem, "echo just text").0, "just text\r\n");
        // touch keeps what is there.
        run_on(&mut shell, &mut mem, "touch notes/a.txt");
        assert_eq!(mem.get("notes/a.txt"), Some(&Some(b"hello wolf\n".to_vec())));
        // cp and mv into a folder keep the name; to a new name rename.
        assert_eq!(run_on(&mut shell, &mut mem, "cp hello.txt notes").0, "");
        assert_eq!(mem.get("notes/hello.txt"), Some(&Some(b"hi".to_vec())));
        assert_eq!(run_on(&mut shell, &mut mem, "mv notes/a.txt notes/b.txt").0, "");
        assert!(mem.get("notes/a.txt").is_none() && mem.get("notes/b.txt").is_some());
        assert_eq!(run_on(&mut shell, &mut mem, "cp docs x").0, "cp: is_a_folder\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "mv a").0, "mv: takes two names\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "rm a b").0, "rm: takes one name\r\n");
        // rm: a folder must be empty; never the root.
        assert_eq!(run_on(&mut shell, &mut mem, "rm notes").0, "rm: not_empty\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "rm /").0, "rm: not the root\r\n");
        run_on(&mut shell, &mut mem, "rm notes/b.txt");
        run_on(&mut shell, &mut mem, "rm notes/hello.txt");
        assert_eq!(run_on(&mut shell, &mut mem, "rm notes").0, "");
        assert!(mem.get("notes").is_none());
        // edit hands the file to WolfEditor, new or not; not a folder.
        run_on(&mut shell, &mut mem, "cd docs");
        assert_eq!(run_on(&mut shell, &mut mem, "edit readme.txt"), (String::new(), Some("edit"), Action::Edit));
        assert_eq!(shell.edit_path(), "docs/readme.txt");
        assert_eq!(run_on(&mut shell, &mut mem, "edit new.txt").2, Action::Edit);
        assert_eq!(shell.edit_path(), "docs/new.txt");
        assert_eq!(run_on(&mut shell, &mut mem, "edit /docs").0, "edit: is_a_folder\r\n");
        // The help lists them; commands that only share a prefix are not.
        assert!(run_on(&mut shell, &mut mem, "help").0.contains("files: pwd ls cd cat"));
        assert_eq!(run_on(&mut shell, &mut mem, "lsx").1, Some("unknown"));
    }

    #[test]
    fn the_line_moves_by_cells_over_wide_characters_and_marks() {
        let mut shell = Shell::new();
        shell.input("漢e\u{301}x".as_bytes(), facts);
        // Left over x, the accented e (one cell, both scalars) and 漢 (two).
        let reply = shell.input(b"\x1b[D\x1b[D\x1b[D", facts);
        assert_eq!(reply.as_bytes(), b"\x1b[1D\x1b[1D\x1b[2D");
        // Backspace after it takes the e and its mark together.
        shell.input(b"\x1b[C\x1b[C", facts);
        shell.input(b"\x7f", facts);
        assert_eq!(shell.line(), "漢x".as_bytes());
    }

    const PROGRAMS: Programs = &[("hello", "prints a greeting"), ("fault", "is stopped")];

    fn ran(end: RunEnd, output: &[u8]) -> Ran {
        let mut ran = Ran { pid: 3, end, syscalls: 35, frames: 7, ..Ran::refused("") };
        ran.output[..output.len()].copy_from_slice(output);
        ran.len = output.len();
        ran
    }

    #[test]
    fn run_lists_programs_and_names_the_one_to_start() {
        let mut shell = Shell::new();
        let reply = shell.input(b"run\r", facts);
        assert_eq!(reply.ran, Some("run"));
        assert!(text(&reply).contains("no programs"));
        shell.set_programs(PROGRAMS);
        let reply = shell.input(b"run\r", facts);
        assert!(text(&reply).contains("  hello   prints a greeting\r\n  fault   is stopped\r\n"));
        assert!(reply.as_bytes().ends_with(PROMPT));
        // A known name: the desk starts it, and the prompt waits for it.
        let reply = shell.input(b"run fault\r", facts);
        assert_eq!((reply.ran, reply.action), (Some("run"), Action::Run));
        assert!(!reply.as_bytes().ends_with(PROMPT));
        assert_eq!(shell.program_name(), "fault");
        let reply = shell.input(b"  run   hello  \r", facts);
        assert_eq!(reply.action, Action::Run);
        assert_eq!(shell.program_name(), "hello");
    }

    #[test]
    fn run_refuses_unknown_names_and_is_not_a_prefix_match() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        for line in ["run hell", "run hello2", "run hello fault", "run ../hello"] {
            let mut bytes = line.as_bytes().to_vec();
            bytes.push(b'\r');
            let reply = shell.input(&bytes, facts);
            assert_eq!((reply.ran, reply.action), (Some("run"), Action::None), "{line}");
            assert!(text(&reply).contains("no program named"), "{line}");
            assert!(reply.as_bytes().ends_with(PROMPT));
        }
        // Not the run command at all.
        assert_eq!(shell.input(b"runner\r", facts).ran, Some("unknown"));
        assert_eq!(shell.program_name(), "hello");
    }

    #[test]
    fn finish_run_shows_output_then_how_it_ended() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        shell.input(b"run hello\r", facts);
        let reply = shell.finish_run(&ran(RunEnd::Exited(0), b"Hi!\n"));
        assert_eq!(
            text(&reply),
            format!("Hi!\r\n[hello] exited with status 0\r\n  pid 3, 35 system calls, 7 frames freed\r\n{}",
                core::str::from_utf8(PROMPT).unwrap()),
        );
        shell.input(b"run fault\r", facts);
        let reply = shell.finish_run(&ran(RunEnd::Fault { vector: 14, rip: 0x401020 }, b"no newline"));
        assert!(text(&reply).starts_with("no newline\r\n[fault] stopped by a page fault at 0x0000000000401020\r\n"));
        for (end, words) in [
            (RunEnd::Fault { vector: 13, rip: 1 }, "general protection fault"),
            (RunEnd::Fault { vector: 6, rip: 1 }, "invalid opcode"),
            (RunEnd::Fault { vector: 0, rip: 1 }, "divide error"),
            (RunEnd::Fault { vector: 3, rip: 1 }, "CPU exception"),
            (RunEnd::Budget, "used up its system calls"),
            (RunEnd::BadFrame, "not its own"),
            (RunEnd::Exited(42), "exited with status 42"),
        ] {
            let reply = shell.finish_run(&ran(end, b""));
            assert!(text(&reply).contains(words), "{end:?}");
            assert!(reply.as_bytes().ends_with(PROMPT));
        }
    }

    #[test]
    fn finish_run_shows_refusals_and_marks_odd_or_cut_output() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        shell.input(b"run hello\r", facts);
        let reply = shell.finish_run(&Ran::refused("not enough free memory"));
        assert_eq!(
            text(&reply),
            format!("[hello] could not start: not enough free memory\r\n{}", core::str::from_utf8(PROMPT).unwrap()),
        );
        let mut cut = ran(RunEnd::Exited(0), b"a\x07\xffb\n");
        cut.truncated = true;
        let reply = shell.finish_run(&cut);
        assert!(text(&reply).starts_with("a??b\r\n(more output was cut)\r\n[hello] exited"));
        // A length past the buffer cannot read beyond it.
        let mut wild = ran(RunEnd::Exited(0), b"");
        wild.len = RUN_OUTPUT + 9;
        wild.output = [b'x'; RUN_OUTPUT];
        assert!(text(&shell.finish_run(&wild)).starts_with(&"x".repeat(RUN_OUTPUT)));
    }
}
