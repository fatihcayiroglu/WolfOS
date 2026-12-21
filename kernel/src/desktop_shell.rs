//! WolfShell: the command line behind the desktop terminal (ADR-0328).
//!
//! The terminal window hands it the bytes a key produced (UTF-8 text,
//! Enter as `\r`, Backspace as DEL, escape sequences for the other keys);
//! it edits one line, echoes what the terminal must show, and on Enter runs
//! the line. Commands are the same exact names the COM1 console accepts
//! (`shell_command`), plus `layout tr` and `layout us`. Anything it cannot
//! do itself (halting, power, a layout change) comes back as an [`Action`]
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

/// The shell's line and state.
pub struct Shell {
    line: [u8; LINE],
    len: usize,
    /// The line outgrew `LINE`; it runs as too long, never truncated.
    overflow: bool,
    /// Inside an escape sequence the terminal sent for a non-text key.
    escape: Escape,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Escape {
    No,
    Started,
    /// Inside a CSI or SS3 sequence, waiting for its final byte.
    Sequence,
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

impl Shell {
    pub const fn new() -> Self {
        Self { line: [0; LINE], len: 0, overflow: false, escape: Escape::No }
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
            match self.escape {
                Escape::Started => {
                    self.escape = if byte == b'[' || byte == b'O' { Escape::Sequence } else { Escape::No };
                    continue;
                }
                Escape::Sequence => {
                    if (0x40..=0x7e).contains(&byte) {
                        self.escape = Escape::No;
                    }
                    continue;
                }
                Escape::No => {}
            }
            match byte {
                0x1b => self.escape = Escape::Started,
                b'\r' | b'\n' => {
                    reply.put(b"\r\n");
                    let read = facts.take().map(|facts| facts());
                    self.run(read.unwrap_or_default(), &mut reply);
                    self.len = 0;
                    self.overflow = false;
                    if reply.action != Action::Halt {
                        reply.put(PROMPT);
                    }
                    // A command ends the call: what follows Enter is the
                    // next line, typed after the command's output.
                    break;
                }
                0x7f | 0x08 => {
                    if self.overflow {
                        continue;
                    }
                    // Remove one whole UTF-8 character.
                    let mut cut = self.len;
                    while cut > 0 {
                        cut -= 1;
                        if self.line[cut] & 0xc0 != 0x80 {
                            break;
                        }
                    }
                    if cut != self.len {
                        self.len = cut;
                        reply.put(b"\x08 \x08");
                    }
                }
                0x03 => {
                    reply.put(b"^C\r\n");
                    reply.put(PROMPT);
                    self.len = 0;
                    self.overflow = false;
                }
                0x0c => {
                    reply.put(b"\x1b[2J\x1b[H");
                    reply.put(PROMPT);
                    reply.put(&self.line[..self.len]);
                }
                0x20..=0xff if byte != 0x7f => {
                    if self.len < LINE && !self.overflow {
                        self.line[self.len] = byte;
                        self.len += 1;
                        reply.put(&[byte]);
                    } else {
                        self.overflow = true;
                    }
                }
                _ => {}
            }
        }
        reply
    }

    fn run(&self, facts: Facts, reply: &mut Reply) {
        let line = trim(&self.line[..self.len]);
        match line {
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
            _ => {}
        }
        let command = if self.overflow { Command::TooLong } else { Command::parse(line) };
        reply.ran = Some(name(command));
        match command {
            Command::Empty => {}
            Command::Help => reply.put(
                b"commands:\r\n  help about cpu pci mem status clear\r\n  layout tr | layout us\r\n  halt poweroff reboot\r\n  keys: Backspace, Ctrl-C cancels, Ctrl-L clears\r\n",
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
    fn output_is_bounded() {
        let mut reply = Reply::new();
        for _ in 0..OUTPUT {
            reply.put(b"xy");
        }
        assert!(reply.truncated());
        assert!(reply.as_bytes().len() <= OUTPUT);
    }
}
