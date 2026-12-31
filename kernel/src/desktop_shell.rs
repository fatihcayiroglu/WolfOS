//! WolfShell: the command line behind the desktop terminal (ADR-0328).
//!
//! The terminal window hands it the bytes a key produced (UTF-8 text,
//! Enter as `\r`, Backspace as DEL, escape sequences for the other keys);
//! it edits one line, echoes what the terminal must show, and on Enter runs
//! the line. Commands are the same exact names the COM1 console accepts
//! (`shell_command`), plus `layout CODE`, `layouts` and the `font` diagnostic.
//! Anything it cannot do itself (halting, power, a layout change, opening a
//! file in WolfEditor) comes back as an [`Action`] for the kernel; the
//! machine's figures come from a [`Facts`] snapshot the kernel reads at that
//! moment. File commands (`pwd ls cd cat mkdir touch rm mv cp edit echo`,
//! ADR-0339, and `trash`, ADR-0489) work on the desktop's volume through a [`Volume`], with a
//! working folder the shell keeps.
//!
//! Pure: no devices, no allocation, bounded output.

#[cfg(test)]
#[path = "shell_command.rs"]
mod shell_command;

#[cfg(not(test))]
use crate::shell_command;
use shell_command::Command;
use wolfos_model::comfort::{Alert, Edges, Filter, Ink, PAUSES};
use wolfos_model::write_behind::Progress;
use wolfos_model::screen_modes::{self, SCREENS};
use wolfos_model::screenshot::Shot;
use wolfos_model::display_features::Features;
use wolfos_model::wolfgpu_backend::Report;
use wolfos_model::device_manager::{At, Dma, parse_at};
use wolfos_model::usb_ledger::{self, Trouble};
use wolfos_model::device_profile::{Profile, Seen};
use wolfos_model::{panel_light, power_policy};
use wolfos_model::power_sensors::{Fan, Flow, Readings};
use wolfos_model::ease::{Ease, POINTERS};
use wolfos_model::file_seal::Kind;
use wolfos_model::theme::Accent;
use wolfos_model::questions::{self, Question};
use wolfos_model::tpm_seal::{SEALED, Sealed};
use wolfos_model::vault::{Part, Purpose, Record};
use wolfos_model::file_kinds::{From, shown_by};
use wolfos_model::lens::{Look, ZOOMS};
use wolfos_model::screen_keys;
use wolfos_model::speech::{Language, RATES};
use wolfos_model::screen_setup::{LETTERS, Place, Setup, TYPE, Turn};
use wolfos_model::line_edit::{Did, Line};
use wolfos_model::net_policy::{Access, Name, Policy, Rule};
use wolfos_model::unicode_text;
use wolfos_model::system_disk::Slot;
use wolfos_model::civil_time::{local, parse_zone, weekday, zone_text, Civil, WEEKDAYS};
use wolfos_model::display_viewport::{self, Viewport};

/// Longest line the shell keeps, in bytes.
pub const LINE: usize = 256;
/// Most bytes one call can ask the terminal to show.
pub const OUTPUT: usize = 1024;
/// Bounded, volatile command history, newest first when recalled.
const HISTORY: usize = 16;
/// And its bytes: the desk is on the kernel's stack.
const HISTORY_BYTES: usize = 1024;
const COMPLETIONS: &[&[u8]] = &[
    b"help", b"about", b"cpu", b"pci", b"mem", b"status", b"clear",
    b"layout tr", b"layout us", b"layout de", b"layouts", b"scale auto", b"screens", b"resolution", b"font",
    b"access", b"access theme ", b"access accent ", b"access effects ", b"access contrast ", b"access sticky ", b"access pointer ", b"access magnify ", b"access reader ", b"access keys ", b"access slow ", b"access bounce ", b"access filter ", b"access alerts ", b"access motion ", b"access edges ", b"access voice ", b"access speed ", b"access volume ", b"access tree", b"halt", b"poweroff", b"reboot", b"sleep", b"hibernate", b"lock", b"vault", b"vault set", b"vault set tpm", b"vault recovery", b"vault remove", b"vault lock ", b"vault files", b"vault files on", b"vault files off", b"people", b"people add ", b"people remove ", b"people name ", b"signout",
    b"pwd", b"ls", b"cd", b"cat", b"mkdir", b"touch", b"rm", b"mv", b"cp", b"edit", b"echo", b"trash", b"trash back ", b"trash empty",
    b"run", b"ps", b"kill", b"nice", b"install", b"disk", b"disk format", b"disk check", b"disk sync", b"disk eject", b"disk install", b"disk update", b"disk rollback", b"disk trust", b"date", b"date zone ", b"smp", b"taskset", b"gpu", b"device", b"device auto",
    b"pkg list", b"pkg info", b"pkg install", b"pkg remove", b"pkg publishers", b"pkg trust", b"pkg distrust", b"mic allow", b"mic deny", b"camera allow", b"camera deny", b"language ",
    b"screenshot", b"sound", b"devices", b"devices errors", b"devices stop ", b"devices reset ", b"sensors", b"power", b"power saver", b"power balanced", b"power performance", b"power lid ", b"energy", b"hw", b"brightness", b"brightness up", b"brightness down", b"brightness auto", b"bluetooth", b"bluetooth find", b"bluetooth pair ", b"bluetooth forget ", b"net", b"net allow", b"net deny", b"net serve", b"net on", b"net off", b"net apps", b"net app", b"net rules", b"net rule",
    b"open ", b"settings", b"files", b"monitor", b"editor",
];
/// The commands whose last word Tab completes with the volume's names.
const NAMING: &[&[u8]] = &[b"ls", b"cd", b"cat", b"rm", b"mv", b"cp", b"edit", b"touch", b"mkdir", b"run", b"open", b"files", b"editor", b"install", b"trash"];
/// The most names a second Tab shows.
const CHOICES: usize = 48;

/// The desktop's applications a command opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum App {
    Terminal,
    Monitor,
    Settings,
    /// On the folder `Shell::edit_path` names.
    Files,
    Editor,
}

impl App {
    fn find(name: &[u8]) -> Option<Self> {
        let short = if name.len() > 4 && name[..4].eq_ignore_ascii_case(b"wolf") { &name[4..] } else { name };
        [(&b"terminal"[..], Self::Terminal), (b"monitor", Self::Monitor), (b"settings", Self::Settings), (b"files", Self::Files), (b"editor", Self::Editor)]
            .into_iter().find(|(own, _)| short.eq_ignore_ascii_case(own)).map(|(_, app)| app)
    }
}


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
    /// How the screens stand, and their interface scales (ADR-0455).
    pub setup: Setup,
    /// What each screen shows and could show (ADR-0436).
    pub screens: [screen_modes::Info; screen_modes::SCREENS],
    /// Seconds since 1970 in UTC, if the machine has a clock.
    pub unix: Option<u64>,
    /// The user's time zone, in minutes east of UTC.
    pub zone: i16,
    /// Whether there is a sound device the screen reader is heard on.
    pub sound: bool,
    /// Whether the firmware gave a power plan (FADT and `\_S5`).
    pub power_plan: bool,
    /// Whether there is a TPM the passphrase's key can be kept in (ADR-0525).
    pub tpm: bool,
    /// Why the machine can't sleep, if it can't (ADR-0506).
    pub no_sleep: Option<&'static str>,
    /// How bright the machine's own screen is while it is used, where that
    /// can be set (ADR-0510).
    pub panel: Option<panel_light::Now>,
    /// What kind of machine the firmware describes (ADR-0469).
    pub device: Seen,
    /// How it started, its processor and input, and its IOMMU (ADR-0600).
    pub machine: Machine,
}

/// What `hw` tells: the facts a compatibility report needs (ADR-0600).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Machine {
    /// `uefi` or `bios`.
    pub firmware: &'static str,
    pub cpu: &'static str,
    /// `none` when CPUID says the machine is not virtual.
    pub hypervisor: &'static str,
    pub keyboard: &'static str,
    pub pointer: &'static str,
    /// The remapping unit's status code, and why.
    pub iommu: &'static str,
    pub iommu_detail: &'static str,
    /// What the person can do about it.
    pub iommu_advice: &'static str,
    /// The commit this kernel was built from, or `unknown`.
    pub build: &'static str,
    /// `hpet`, or `none`: then the network stays off (ADR-0605).
    pub clock: &'static str,
    /// What the desktop does with disks: `live` writes none (ADR-0604).
    pub disks: &'static str,
    /// How the boot CPU's LINT0 takes the 8259's interrupts, which the PS/2
    /// keyboard, mouse and clock come by: `external`, `masked` or `other`.
    pub lint0: &'static str,
}

/// A reason as people write it; the serial log has `port_reset_timeout`.
/// With a precision no more letters than that.
pub struct Spaced(pub &'static str);

impl core::fmt::Display for Spaced {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut letters = self.0.chars().take(f.precision().unwrap_or(usize::MAX));
        letters.try_for_each(|letter| core::fmt::Write::write_char(f, if letter == '_' { ' ' } else { letter }))
    }
}

/// Where a device is: on the PCI buses, or in a USB port (ADR-0479).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DevicePlace {
    Pci(At),
    Usb(usb_ledger::Port),
}

impl DevicePlace {
    fn parse(text: &[u8]) -> Option<Self> {
        parse_at(text).map(Self::Pci).or_else(|| usb_ledger::Port::parse(text).map(Self::Usb))
    }
}

impl core::fmt::Display for DevicePlace {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Pci((bus, device, function)) => write!(f, "{bus:02x}:{device:02x}.{function:x}"),
            Self::Usb(port) => port.fmt(f),
        }
    }
}

/// One device, as `devices` shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceInfo {
    pub at: DevicePlace,
    /// Vendor, device, as far as it told.
    pub ids: Option<(u16, u16)>,
    pub kind: &'static str,
    /// What a USB device calls itself.
    pub name: usb_ledger::Name,
    /// What WolfOS does with it.
    pub support: &'static str,
    /// The same in one word.
    pub word: &'static str,
    /// Whether it can reach memory by itself; a USB device can't.
    pub dma: Option<Dma>,
    /// Part of the machine rather than a device of its user.
    pub system: bool,
}

// Only the desktop with a USB host of its own has one to tell of.
#[cfg(any(test, protected_desktop))]
impl DeviceInfo {
    /// One on a USB port.
    pub fn usb(entry: &usb_ledger::Entry) -> Self {
        Self {
            at: DevicePlace::Usb(entry.port),
            ids: entry.ids,
            kind: entry.kind,
            name: entry.name,
            support: entry.state.label(),
            word: entry.state.word(),
            dma: None,
            system: false,
        }
    }
}

/// As many as one reply holds.
const DEVICES_PER_PAGE: usize = 10;

/// What the kernel must do after the shell's output is shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Halt,
    Poweroff,
    Reboot,
    /// Suspend to RAM (ADR-0506).
    Sleep,
    /// Switch off with the memory on the disk (ADR-0509).
    Hibernate,
    /// Lock the desktop, or ask for a passphrase for this (ADR-0524).
    Lock,
    Ask(Purpose),
    /// Seal the files on the disk, or open them for good (ADR-0534).
    Seal(bool),
    /// End what runs and have the next person in (ADR-0531).
    SignOut,
    /// Open `Shell::edit_path` in WolfEditor.
    Edit,
    /// Open an application, or show it if it is open.
    Open(App),
    /// Show the file `Shell::edit_path` with this program.
    Show(&'static str),
    /// Switch the terminal's keyboard layout.
    Layout(KeyLayout),
    /// Show the interface at this scale, in percent; 0 follows the screen.
    Scale(u16),
    /// Have the screens stand like this.
    Setup(Setup),
    /// Try this size on a screen; none switches the second one off.
    Resolution(usize, Option<(u32, u32)>),
    /// Show times this many minutes east of UTC.
    Zone(i16),
    /// What the user decided about the network changed: keep it.
    Network,
    /// Say what the windows are made of, for those who hear them.
    Tree,
    /// Save a picture of the desktop on WolfFiles' volume.
    Screenshot(Shot),
    /// A foreground process runs; the prompt waits for
    /// [`Shell::ended`] to report it.
    Wait,
}

/// The screen a command names with its number first, and the rest; without a
/// number, none.
fn screen_named(wanted: &[u8]) -> (Option<usize>, &[u8]) {
    match wanted {
        [digit @ b'1'..=b'2', rest @ ..] if rest.first().is_none_or(|&b| b == b' ') => (Some(usize::from(digit - b'1')), trim(rest)),
        all => (None, all),
    }
}

/// `scale`: what fits this screen, and the one in use; `scale auto` or
/// `scale 150` asks the desktop for it (ADR-0432), on both screens, and
/// `scale 2 150` on one.
fn scale_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("scale");
    let (named, wanted) = screen_named(wanted);
    let screen = named.unwrap_or(0);
    let info = facts.screens[screen];
    let density = (|| display_viewport::density(info.size?, info.millimetres?))();
    let size = if screen == 0 { Some((facts.width, facts.height)) } else { info.size.map(|(w, h)| (w.into(), h.into())) };
    let Some(size) = size else { return reply.put(b"no second screen\r\n") };
    let (width, height) = facts.setup.turns[screen].facing(size);
    let fits = |percent| Viewport::chosen(width, height, percent, density);
    let percent = match wanted.strip_suffix(b"%").unwrap_or(wanted) {
        b"auto" => Some(display_viewport::AUTO),
        text => core::str::from_utf8(text).ok().and_then(|t| t.parse().ok()).filter(|&p| p != display_viewport::AUTO),
    };
    if let Some((percent, view)) = percent.and_then(|percent| Some((percent, fits(percent)?))) {
        let (width, height) = view.logical_size();
        reply.action = match named {
            None => Action::Scale(percent),
            Some(screen) => {
                let mut setup = facts.setup;
                setup.scales[screen] = percent;
                Action::Setup(setup)
            }
        };
        reply.put(b"interface: ");
        reply.number(width.into());
        reply.put(b"x");
        reply.number(height.into());
        return reply.put(b"\r\n");
    }
    reply.put(b"scale auto");
    for percent in display_viewport::SCALES {
        if percent != display_viewport::AUTO && fits(percent).is_some() {
            reply.put(b" | ");
            reply.number(percent.into());
        }
    }
    reply.put(b"\r\nnow ");
    if facts.setup.scales[screen] == display_viewport::AUTO {
        reply.put(b"auto\r\n");
    } else {
        reply.number(facts.setup.scales[screen].into());
        reply.put(b"%\r\n");
    }
}

/// `gpu`: what drives each screen, and what it has done (ADR-0466).
fn gpu_command(procs: &mut dyn Processes, reply: &mut Reply) {
    for screen in 0..SCREENS {
        let report = procs.gpu(screen);
        if report.name.is_empty() {
            continue;
        }
        reply.put(b"screen ");
        reply.number(screen as u64 + 1);
        reply.put(b": ");
        reply.put(report.name.as_bytes());
        if report.memory != 0 {
            reply.put(b", ");
            reply.number(report.memory >> 20);
            reply.put(b" MiB");
        }
        if !report.engine {
            reply.put(b", pixels moved by the CPU\r\n");
            screen_features(&report.screen, reply);
            continue;
        }
        reply.put(b", 2D engine without DMA\r\n  filled ");
        reply.number(report.fills);
        reply.put(b", copied ");
        reply.number(report.copies);
        reply.put(b", ");
        reply.number(report.pixels / 1_000_000);
        reply.put(b" million pixels, reset ");
        reply.number(report.resets.into());
        if report.beside {
            reply.put(b"\r\n  shown at refreshes ");
            reply.number(report.shown - report.untimed);
            reply.put(b", without one ");
            reply.number(report.untimed);
            reply.put(b", windows moved ");
            reply.number(report.moved);
        } else {
            reply.put(b"\r\n  no room to paint beside the picture");
        }
        reply.put(b"\r\n");
        screen_features(&report.screen, reply);
    }
    let (changes, micros) = procs.painted();
    if changes != 0 {
        reply.put(b"the CPU painted ");
        reply.number(changes);
        reply.put(b" changes, ");
        reply.number(micros / changes);
        reply.put(b" us each\r\n");
    }
    reply.put(b"programs draw with the CPU (WolfGFX)\r\n");
}

/// What a screen says it can do, and that a varying refresh and HDR are not
/// used: no card here is driven that sends them.
fn screen_features(screen: &Features, reply: &mut Reply) {
    if let Some(rate) = screen.refresh {
        reply.put(b"  screen prefers ");
        reply.number(u64::from(rate + 500) / 1000);
        reply.put(b" Hz");
        if let Some((least, most)) = screen.range {
            reply.put(b", takes ");
            reply.number(least.into());
            reply.put(b"-");
            reply.number(most.into());
        }
        reply.put(b"\r\n");
    }
    if let Some((kind, least, most)) = screen.vrr {
        reply.put(b"  could vary ");
        reply.number(least.into());
        reply.put(b"-");
        reply.number(most.into());
        reply.put(b" Hz by ");
        reply.put(kind.name().as_bytes());
        reply.put(b" (not used)\r\n");
    }
    if let Some(hdr) = screen.hdr {
        reply.put(match (hdr.pq, hdr.hlg) {
            (true, true) => &b"  could show HDR by PQ and HLG"[..],
            (true, false) => b"  could show HDR by PQ",
            _ => b"  could show HDR by HLG",
        });
        if let Some(peak) = hdr.peak {
            reply.put(b", ");
            reply.number(u64::from(peak + 500) / 1000);
            reply.put(b" cd/m2");
        }
        reply.put(b" (not used)\r\n");
    }
}

/// `screens`: what the screens are and how they stand (ADR-0455);
/// `screens turn 2 90`, `screens second left`, `screens primary 2` and
/// `screens text 150` change it.
fn screens_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("screens");
    let (word, rest) = wanted.iter().position(|&b| b == b' ').map_or((wanted, &b""[..]), |at| (&wanted[..at], trim(&wanted[at..])));
    let mut setup = facts.setup;
    let changed = match word {
        b"turn" => {
            let (screen, turn) = screen_named(rest);
            Turn::find(turn).map(|turn| setup.turns[screen.unwrap_or(0)] = turn)
        }
        b"second" => Place::find(rest).map(|place| setup.place = place),
        b"primary" => match screen_named(rest) {
            (Some(screen), b"") => Some(setup.primary = screen as u8),
            _ => None,
        },
        b"text" if rest == b"auto" => Some(setup.letters = display_viewport::AUTO),
        b"text" => percent(rest, &LETTERS[1..]).map(|size| setup.letters = size),
        b"type" if rest == b"auto" => Some(setup.typed = display_viewport::AUTO),
        b"type" => percent(rest, &TYPE[1..]).map(|size| setup.typed = size),
        _ => None,
    };
    if changed.is_some() {
        reply.action = Action::Setup(setup);
        return;
    }
    for (n, info) in facts.screens.into_iter().enumerate() {
        reply.put(b"screen ");
        reply.number(n as u64 + 1);
        reply.put(b"  ");
        let mut text = [0u8; 11];
        let Some(size) = info.size else {
            reply.put(if info.offered != 0 { b"off\r\n" } else { b"none\r\n" });
            continue;
        };
        reply.put(screen_modes::text(size, &mut text));
        if let Some((across, down)) = info.millimetres {
            reply.put(b"  ");
            reply.number(across.into());
            reply.put(b"x");
            reply.number(down.into());
            reply.put(b" mm");
        }
        reply.put(b"  turn ");
        reply.put(facts.setup.turns[n].name().as_bytes());
        reply.put(b"\r\n");
    }
    reply.put(b"second screen: ");
    reply.put(facts.setup.place.name().as_bytes());
    reply.put(b", primary: ");
    reply.number(u64::from(facts.setup.primary) + 1);
    reply.put(b", text ");
    if facts.setup.letters == display_viewport::AUTO {
        reply.put(b"auto");
    } else {
        reply.number(facts.setup.letters.into());
        reply.put(b"%");
    }
    reply.put(b", terminal ");
    if facts.setup.typed == display_viewport::AUTO {
        reply.put(b"auto");
    } else {
        reply.number(facts.setup.typed.into());
        reply.put(b"%");
    }
    reply.put(b"\r\nscreens turn [1|2] 0|90|180|270\r\nscreens second right|left|above|below|mirror\r\nscreens primary 1|2, screens text auto|100|150|200\r\nscreens type auto|75|100|125|150|175|200|250 (also Ctrl and + - 0)\r\n");
}

/// The one of `sizes` that `text` names, with or without a percent sign.
fn percent(text: &[u8], sizes: &[u16]) -> Option<u16> {
    let text = core::str::from_utf8(text.strip_suffix(b"%").unwrap_or(text)).ok()?;
    sizes.iter().copied().find(|size| text.parse() == Ok(*size))
}

/// `mic allow PID` or `deny`, and the same for the camera: the user's word,
/// which `grant` keeps.
#[inline(never)]
fn consent(reply: &mut Reply, name: &'static str, rest: &[u8], grant: &mut dyn FnMut(u64, bool) -> Result<(), &'static str>) {
    reply.ran = Some(name);
    let mut parts = words(trim(rest));
    let allow = parts.next().and_then(|verb| match verb {
        b"allow" => Some(true),
        b"deny" => Some(false),
        _ => None,
    });
    let pid = parts.next().and_then(|part| core::str::from_utf8(part).ok())
        .and_then(|part| part.parse::<u64>().ok()).filter(|&pid| pid != 0);
    let (Some(allow), Some(pid), None) = (allow, pid, parts.next()) else {
        return reply.line(format_args!("{name} allow PID | {name} deny PID (verified built-in only)"));
    };
    match grant(pid, allow) {
        Ok(()) => reply.line(format_args!(
            "{name} consent {} PID {pid} (until exit or revoke)", if allow { "granted to" } else { "revoked for" },
        )),
        Err(why) => reply.line(format_args!("{name}: {why}")),
    }
}

/// What the sensors say, a line each and in at most 33 columns; false if
/// there are none (ADR-0478).
#[inline(never)]
pub fn sensor_lines(readings: &Readings, put: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> bool {
    let mut any = false;
    let mut line = |text: core::fmt::Arguments<'_>| {
        put(text);
        any = true;
    };
    for (n, battery) in readings.batteries.iter().enumerate() {
        let Some(battery) = battery else { continue };
        let flow = match battery.flow {
            Flow::Idle => "not in use",
            Flow::Charging => "charging",
            Flow::Discharging => "in use",
        };
        match battery.percent() {
            Some(percent) => line(format_args!("Battery {}   {percent}%, {flow}", n + 1)),
            None => line(format_args!("Battery {}   level not known", n + 1)),
        }
        if let Some(minutes) = battery.minutes() {
            line(format_args!("  {}:{:02} h until {}", minutes / 60, minutes % 60, if battery.flow == Flow::Charging { "full" } else { "empty" }));
        }
        match (battery.health(), battery.cycles) {
            (Some(health), Some(cycles)) => line(format_args!("  health {health}%, {cycles} cycles")),
            (Some(health), None) => line(format_args!("  health {health}%")),
            (None, Some(cycles)) => line(format_args!("  {cycles} cycles")),
            (None, None) => {}
        }
    }
    if let Some(adapter) = readings.adapter {
        line(format_args!("Charger     {}", if adapter { "connected" } else { "not connected" }));
    }
    if let Some(open) = readings.lid_open {
        line(format_args!("Lid         {}", if open { "open" } else { "closed" }));
    }
    for zone in readings.zones.iter().flatten() {
        let name = core::str::from_utf8(&zone.name).unwrap_or("zone").trim_end_matches('_');
        let (sign, tenths) = (if zone.now < 0 { "-" } else { "" }, zone.now.unsigned_abs());
        line(format_args!("Heat {name:<6} {sign}{}.{} C", tenths / 10, tenths % 10));
    }
    for (n, fan) in readings.fans.iter().enumerate() {
        match fan {
            Some(Fan { speed: Some(speed), .. }) => line(format_args!("Fan {}       {speed} turns a minute", n + 1)),
            Some(Fan { running: Some(running), .. }) => line(format_args!("Fan {}       {}", n + 1, if *running { "on" } else { "off" })),
            _ => {}
        }
    }
    any
}

/// Why the memory is not put on the disk: nobody said that it may lie there
/// without a key that is kept elsewhere (ADR-0513).
#[cfg(protected_desktop)]
pub const NOT_ALLOWED: &str = "the_disk_would_show_what_is_open";

/// `people`: who uses this machine, and who else may (ADR-0531).
#[inline(never)]
fn people_command(wanted: &[u8], facts: Facts, reply: &mut Reply, volume: &mut dyn Volume) {
    reply.ran = Some("people");
    let (verb, name) = wanted.split_at(wanted.iter().position(|&b| b == b' ').unwrap_or(wanted.len()));
    let change = match (verb, trim(name)) {
        (b"", _) => None,
        (b"add", [_, ..]) if facts.setup.vault.is_none() => {
            return reply.put(b"nobody was added: without a passphrase of your own your files would be\r\nanybody's. `vault set` chooses one\r\n");
        }
        (b"add", name @ [_, ..]) => Some((PeopleChange::Add, name)),
        (b"remove", name @ [_, ..]) => Some((PeopleChange::Remove, name)),
        (b"name", name @ [_, ..]) => Some((PeopleChange::Call, name)),
        _ => return reply.put(b"people, people add|remove NAME, people name YOURS, signout\r\n"),
    };
    if let Some((change, name)) = change {
        if let Err(why) = volume.change_people(change, core::str::from_utf8(name).unwrap_or("")) {
            reply.ran = Some("people_failed");
            reply.put(b"people: ");
            reply.put(why);
            return reply.put(b"\r\n");
        }
        reply.put(match change {
            PeopleChange::Add => &b"added: they choose a passphrase when they first come; `signout` lets them\r\n"[..],
            PeopleChange::Remove => b"gone, and their files are in the trash\r\n",
            PeopleChange::Call => b"",
        });
    }
    let mut first = true;
    volume.people(&mut |name, here| {
        reply.line(format_args!("  {name}{}{}", if first { ", the owner" } else { "" }, if here { " (here)" } else { "" }));
        first = false;
    });
}

/// Whether the TPM also asks how the machine started (ADR-0539).
pub fn asks_for_this_start(vault: &Record, volume: &mut dyn Volume) -> bool {
    let mut kept = [0; SEALED];
    let len = if vault.chip { volume.read(vault.file(*b"tpm").as_str(), &mut kept).unwrap_or(0) } else { 0 };
    Sealed::read(&kept[..len]).is_some_and(|sealed| sealed.bound())
}

/// What WolfSettings asks of the passphrase, as `vault` with these words does
/// it.
#[inline(never)]
pub fn vault_reply(wanted: &[u8], facts: Facts, volume: &mut dyn Volume) -> Reply {
    let mut reply = Reply::new();
    vault_command(wanted, facts, &mut reply, volume);
    reply
}

/// `vault`: whether there is a passphrase, and what it guards (ADR-0524).
#[inline(never)]
fn vault_command(wanted: &[u8], facts: Facts, reply: &mut Reply, volume: &mut dyn Volume) {
    reply.ran = Some("vault");
    let mut setup = facts.setup;
    let there = setup.vault.is_some();
    match wanted {
        b"" => {}
        b"set tpm" | b"set start" if !facts.tpm => return reply.put(b"this machine has no TPM WolfOS can use\r\n"),
        b"set start" if let Err(why) = volume.start_is_measured() => {
            reply.put(b"vault set start: ");
            reply.put(why);
            return reply.put(b"\r\n");
        }
        b"set" | b"set tpm" | b"set start" => {
            let part = match wanted {
                b"set" => Part::Nowhere,
                b"set tpm" => Part::Tpm,
                _ => Part::TpmForThisStart,
            };
            reply.action = Action::Ask(if there { Purpose::Replace(part) } else { Purpose::Set(part) });
            return;
        }
        b"remove" if there && volume.sealing() != Kind::Open => {
            return reply.put(b"it stays: only it opens your files. `vault files off` opens them for good\r\n");
        }
        b"remove" if there => {
            reply.action = Action::Ask(Purpose::Remove);
            return;
        }
        b"recovery" if there => {
            reply.action = Action::Ask(Purpose::Spare);
            return;
        }
        b"lock auto" | b"lock manual" => {
            setup.patient = wanted == b"lock manual";
            reply.action = Action::Setup(setup);
        }
        b"files" | b"files on" | b"files off" if there => return files_command(wanted, vault_spare(facts), reply, volume),
        b"remove" | b"recovery" | b"files" | b"files on" | b"files off" => {}
        _ => return reply.put(b"vault set [tpm | start] | recovery | remove, vault lock auto | manual,\r\nvault files [on | off]\r\n"),
    }
    let Some(vault) = &setup.vault else {
        return reply.put(b"no passphrase: the desktop does not lock and nothing is kept secret\r\nfrom who has the disk. `vault set` chooses one\r\n");
    };
    reply.line(format_args!("passphrase: set; trying one takes {} MiB, {} times over", vault.cost.blocks / 1024, vault.cost.passes));
    if vault.chip {
        reply.put(b"a part of its key is in this machine's TPM: without that, or once it is\r\ncleared, only a recovery key opens, and the TPM stops who tries many passphrases\r\n");
        reply.put(if asks_for_this_start(vault, volume) {
            b"it opens only when the machine started as it did then: after new firmware or\r\n`disk trust` open with the recovery key and give `vault set start` again\r\n"
        } else {
            b"`vault set start` also asks that the machine starts as it did now\r\n"
        });
    } else if facts.tpm {
        reply.put(b"`vault set tpm` keeps a part of its key in this machine's TPM\r\n");
    }
    reply.put(if vault.spare {
        b"recovery key: there is one; `vault recovery` makes another in its place\r\n"
    } else {
        b"recovery key: none; `vault recovery` makes one, for a sheet of paper\r\n"
    });
    reply.put(if setup.patient {
        b"locks: when told to (Wolf+L, `lock`)\r\n"
    } else {
        b"locks: when the screen goes dark, before sleep, and on Wolf+L or `lock`\r\n"
    });
    reply.put(b"hibernation: only the passphrase opens it\r\n");
    say_sealing(volume.sealing(), reply);
}

fn vault_spare(facts: Facts) -> bool {
    facts.setup.vault.is_some_and(|vault| vault.spare)
}

/// `vault files`: whether the files on the disk are sealed (ADR-0534).
#[inline(never)]
fn files_command(wanted: &[u8], spare: bool, reply: &mut Reply, volume: &mut dyn Volume) {
    let now = volume.sealing();
    let begun = match (wanted, now) {
        (b"files on" | b"files off", Kind::Locked) => return reply.put(b"they are sealed: `lock` and your passphrase open them first\r\n"),
        (b"files on", _) if !volume.storage().persistent => return reply.put(b"there is no disk: these files are only in memory\r\n"),
        (b"files on", Kind::Open | Kind::Turning { opening: true, .. }) => true,
        (b"files off", Kind::Sealed | Kind::Erasing(_) | Kind::Turning { opening: false, .. }) => false,
        _ => return say_sealing(now, reply),
    };
    reply.action = Action::Seal(begun);
    if begun {
        reply.put(b"your files are being sealed, their names too; go on with your work.\r\n`vault files` says how far it is\r\n");
        if !spare {
            reply.put(b"Without the passphrase nobody ever reads them again: `vault recovery`\r\nmakes a key for a sheet of paper\r\n");
        }
    } else {
        reply.put(b"your files are being opened: then whoever has the disk reads them\r\n");
    }
}

fn say_sealing(now: Kind, reply: &mut Reply) {
    match now {
        Kind::Open => reply.put(b"files: whoever has the disk reads them; `vault files on` seals them\r\n"),
        Kind::Locked => reply.put(b"files: sealed, and locked: `lock` and your passphrase open them\r\n"),
        Kind::Sealed => reply.put(b"files: sealed; whoever has the disk sees only sizes and dates\r\n"),
        Kind::Turning { opening, turned, left } => {
            reply.line(format_args!("files: being {}, {turned} so far", if opening { "opened" } else { "sealed" }));
            if left != 0 {
                reply.line(format_args!("{left} could not be: they are damaged, or there is no room"));
            }
        }
        Kind::Erasing(done) => reply.line(format_args!("files: sealed; what lay there before is being erased, {done} %")),
    }
}

/// `power`: how the machine treats power (ADR-0487); `power saver` and the
/// others choose, and `power lid off` what closing the lid does.
#[inline(never)]
fn power_command(wanted: &[u8], facts: Facts, readings: &Readings, reply: &mut Reply) {
    reply.ran = Some("power");
    let mut setup = facts.setup;
    if !wanted.is_empty() {
        let mut parts = words(wanted);
        let chosen = match (parts.next(), parts.next(), parts.next()) {
            (Some(b"lid"), Some(code), None) => power_policy::Lid::find(code).map(|lid| setup.lid = lid),
            (Some(b"hibernate"), Some(code), None) => [(&b"unprotected"[..], true), (b"off", false)].iter().find(|(name, _)| *name == code).map(|&(_, exposed)| setup.exposed = exposed),
            (Some(code), None, _) => power_policy::Profile::find(code).map(|power| setup.power = power),
            _ => None,
        };
        if chosen.is_none() {
            return reply.put(b"power saver | balanced | performance, power lid nothing | dark | sleep |\r\n  hibernate | off\r\npower hibernate unprotected | off\r\n");
        }
        reply.action = Action::Setup(setup);
    }
    let battery = power_policy::on_battery(readings);
    reply.line(format_args!("power: {}, {}", setup.power.name(), if battery { "on battery" } else { "not on battery" }));
    match setup.power.darkens(battery) {
        Some((dim, dark)) => reply.line(format_args!("screen: dim after {} min without input, off after {}", dim / 60, dark / 60)),
        None => reply.line(format_args!("screen: stays on")),
    }
    reply.line(format_args!("lid closed: {}", setup.lid.name()));
    reply.put(if setup.vault.is_some() { b"hibernation: only the passphrase opens it\r\n" } else if setup.exposed { b"hibernation: allowed, readable by who has the disk\r\n" } else { b"hibernation: off\r\n" });
}

/// Milliwatts, shown in watts.
pub struct Watts(pub u32);

impl core::fmt::Display for Watts {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{} W", self.0 / 1000, self.0 % 1000 / 100)
    }
}

/// `energy`: what the machine uses, and which programs (ADR-0511).
#[inline(never)]
fn energy_command(procs: &mut dyn Processes, reply: &mut Reply) {
    /// Those that used the most; the reply has no room for all.
    const SHOWN: usize = 8;
    reply.ran = Some("energy");
    if let Some(drawn) = procs.sensors().drawn() {
        reply.line(format_args!("the machine, from its battery: {}", Watts(drawn)));
    }
    let measured = procs.watts();
    match measured {
        Some(used) => reply.line(format_args!("the processors: {}", Watts(used))),
        None => reply.line(format_args!("the processors: not measured on this machine")),
    }
    let mut most: [Option<ProcInfo>; SHOWN] = [None; SHOWN];
    procs.each(&mut |info| {
        let place = most.iter().position(|other| other.is_none_or(|other| other.ticks < info.ticks));
        if let Some(place) = place {
            most[place..].rotate_right(1);
            most[place] = Some(*info);
        }
    });
    for info in most.iter().flatten() {
        // The clock ticks a hundred times a second.
        let (seconds, tenths) = (info.ticks / 100, info.ticks % 100 / 10);
        match procs.joules(info.pid) {
            Some(used) => reply.line(format_args!("{:>5} {:<12} {seconds}.{tenths} s, about {}.{} J", info.pid, info.name.as_str(), used / 1000, used % 1000 / 100)),
            None => reply.line(format_args!("{:>5} {:<12} {seconds}.{tenths} s", info.pid, info.name.as_str())),
        }
    }
}

/// `brightness`: how bright a laptop's own screen is (ADR-0510);
/// `brightness 60` has it so, and `brightness auto` as it was found.
#[inline(never)]
fn brightness_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("brightness");
    let Some(now) = facts.panel else {
        return reply.put(b"brightness: no screen of this machine lets it be set\r\n");
    };
    let chosen = match wanted {
        b"" => return reply.line(format_args!("brightness: {}%{}", now.level, if facts.setup.bright == 0 { ", as the firmware left it" } else { "" })),
        b"auto" => Some(0),
        b"up" => Some(now.brighter),
        b"down" => Some(now.darker),
        number => core::str::from_utf8(number).ok().and_then(|text| text.parse().ok()).filter(|percent| (1..=100).contains(percent)),
    };
    match chosen {
        Some(bright) => reply.action = Action::Setup(Setup { bright, ..facts.setup }),
        None => reply.put(b"brightness 1 to 100 | up | down | auto\r\n"),
    }
}

/// `language`: what the desktop and its programs write (ADR-0533), and what
/// the screen reader speaks with it; `language tr` changes both.
fn language_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("language");
    match Language::find(wanted) {
        Some(language) => reply.action = Action::Setup(Setup { words: language, ease: Ease { language, ..facts.setup.ease }, ..facts.setup }),
        None if wanted.is_empty() => reply.line(format_args!("language: {} ({})", facts.setup.words.code(), facts.setup.words.name())),
        None => {
            reply.put(b"language");
            for (n, language) in Language::ALL.into_iter().enumerate() {
                reply.put(if n == 0 { b" " } else { b" | " });
                reply.put(language.code().as_bytes());
            }
            reply.put(b"\r\n");
        }
    }
}

/// `device`: what kind of machine this is, and why (ADR-0469); `device
/// laptop` chooses, and `device auto` leaves it to the firmware again.
fn device_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("device");
    let Seen { decision, smbios, acpi } = facts.device;
    let chosen = match wanted {
        b"" => facts.setup.device,
        b"auto" => None,
        code => match Profile::find(code) {
            Some(profile) => Some(profile),
            None => {
                reply.put(b"device auto");
                for profile in Profile::all() {
                    reply.put(b" | ");
                    reply.put(profile.code().as_bytes());
                }
                return reply.put(b"\r\n");
            }
        },
    };
    if !wanted.is_empty() {
        reply.action = Action::Setup(Setup { device: chosen, ..facts.setup });
    }
    reply.put(b"device: ");
    reply.put(chosen.unwrap_or(decision.profile).name().as_bytes());
    reply.put(if chosen.is_some() { b", chosen\r\nfound: " } else { b", found: " });
    if chosen.is_some() {
        reply.put(decision.profile.name().as_bytes());
        reply.put(b", ");
    }
    reply.put(decision.source.reason().as_bytes());
    for (name, value) in [(&b"\r\nmaker: "[..], smbios.maker), (b"\r\nmodel: ", smbios.product)] {
        if let Some(value) = value {
            reply.put(name);
            reply.put(value.as_bytes());
        }
    }
    let said = |found| match found {
        Some(true) => &b"yes"[..],
        Some(false) => b"no",
        None => b"not known",
    };
    reply.put(b"\r\nbattery: ");
    reply.put(said(facts.device.battery()));
    reply.put(b", lid: ");
    reply.put(said(acpi.lid));
    reply.put(b"\r\n");
}

/// `access`: what makes the desktop easier to see and to use (ADR-0458);
/// `access contrast on`, `access sticky off` and `access pointer 200`
/// change it.
/// The machine as a compatibility report needs it (ADR-0600): who made it,
/// how it started, what it is driven with, and why devices are off.
fn hardware(facts: &Facts, reply: &mut Reply) {
    let unknown = |text: &'static str| if text.is_empty() { "unknown" } else { text };
    let smbios = &facts.device.smbios;
    reply.put(b"machine\r\n");
    reply.line(format_args!("  maker: {}", smbios.maker.unwrap_or("unknown")));
    reply.line(format_args!("  product: {}", smbios.product.unwrap_or("unknown")));
    reply.line(format_args!("  firmware: {}", unknown(facts.machine.firmware)));
    reply.line(format_args!("  processor: {}, {} online", unknown(facts.machine.cpu), facts.cpus));
    reply.line(format_args!("  hypervisor: {}", unknown(facts.machine.hypervisor)));
    reply.line(format_args!("  display: {}x{}", facts.width, facts.height));
    reply.line(format_args!("  keyboard: {}, pointer: {}", unknown(facts.machine.keyboard), unknown(facts.machine.pointer)));
    reply.line(format_args!("  pci: {} functions, {} storage, {} network", facts.pci_devices, facts.pci_storage, facts.pci_networks));
    reply.line(format_args!("  iommu: {} ({})", unknown(facts.machine.iommu), unknown(facts.machine.iommu_detail)));
    if !facts.machine.iommu_advice.is_empty() {
        reply.line(format_args!("  {}", facts.machine.iommu_advice));
    }
    reply.line(format_args!("  clock: {}, disks: {}, lint0: {}", unknown(facts.machine.clock), unknown(facts.machine.disks), unknown(facts.machine.lint0)));
    reply.line(format_args!("  build: {}", unknown(facts.machine.build)));
}

fn access_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("access");
    let (word, rest) = wanted.iter().position(|&b| b == b' ').map_or((wanted, &b""[..]), |at| (&wanted[..at], trim(&wanted[at..])));
    if wanted == b"tree" {
        // The desktop writes it before the prompt.
        reply.action = Action::Tree;
        return;
    }
    let mut ease = facts.setup.ease;
    let switch = || match rest {
        b"on" => Some(true),
        b"off" => Some(false),
        _ => None,
    };
    let changed = match word {
        b"theme" => match rest {
            b"light" => Some(ease.light = true),
            b"dark" => Some(ease.light = false),
            _ => None,
        },
        b"accent" => Accent::find(rest).map(|accent| ease.accent = accent),
        b"effects" => switch().map(|on| ease.plain = !on),
        b"contrast" => switch().map(|on| ease.contrast = on),
        b"sticky" => switch().map(|on| ease.sticky = on),
        b"reader" => switch().map(|on| ease.reader = on),
        b"keys" => switch().map(|on| ease.keys = on),
        b"slow" | b"bounce" => {
            let ms = if rest == b"off" { Some(0) } else { core::str::from_utf8(rest).ok().and_then(|text| text.parse().ok()) };
            ms.filter(|ms| PAUSES.contains(ms)).map(|ms| if word == b"slow" { ease.slow = ms } else { ease.bounce = ms })
        }
        b"motion" => switch().map(|on| ease.calm = !on),
        b"edges" => Edges::find(rest).map(|edges| ease.edges = edges),
        b"filter" => Filter::find(rest).map(|filter| ease.filter = filter),
        b"alerts" => Alert::find(rest).map(|alert| ease.alert = alert),
        b"pointer" if Ink::find(rest).is_some() => Ink::find(rest).map(|ink| ease.ink = ink),
        b"board" => screen_keys::Show::find(rest).map(|show| ease.board = show),
        b"voice" => Language::find(rest).map(|language| ease.language = language),
        b"speed" => percent(rest, &RATES).map(|rate| ease.rate = rate),
        b"volume" => core::str::from_utf8(rest.strip_suffix(b"%").unwrap_or(rest)).ok().and_then(|text| text.parse().ok())
            .filter(|&loud: &u8| loud <= 100).map(|loud| ease.loud = loud),
        b"magnify" if Look::find(rest).is_some() => Look::find(rest).map(|look| ease.look = look),
        b"magnify" if rest == b"off" => Some(ease.zoom = ZOOMS[0]),
        b"magnify" => percent(rest, &ZOOMS).map(|size| ease.zoom = size),
        b"pointer" => percent(rest, &POINTERS).map(|size| ease.pointer = size),
        _ => None,
    };
    if changed.is_some() {
        reply.action = Action::Setup(Setup { ease, ..facts.setup });
    }
    let on = |on: bool| if on { &b"on"[..] } else { b"off" };
    reply.put(if ease.light { b"light" } else { b"dark" });
    reply.put(b" theme, high contrast ");
    reply.put(on(ease.contrast));
    reply.put(b", sticky keys ");
    reply.put(on(ease.sticky));
    reply.put(b", pointer ");
    reply.number(ease.pointer.into());
    reply.put(b"% ");
    reply.put(ease.ink.name().as_bytes());
    for (name, ms) in [(&b"\r\nslow keys "[..], ease.slow), (b", bounce keys ", ease.bounce)] {
        reply.put(name);
        if ms == 0 {
            reply.put(b"off");
        } else {
            reply.number(ms.into());
            reply.put(b" ms");
        }
    }
    reply.put(b", colour filter ");
    reply.put(ease.filter.name().as_bytes());
    reply.put(b", alerts ");
    reply.put(ease.alert.name().as_bytes());
    reply.put(b", motion ");
    reply.put(on(!ease.calm));
    reply.put(b", letter edges ");
    reply.put(ease.edges.name().as_bytes());
    reply.put(b"\r\naccent ");
    reply.put(ease.accent.name().as_bytes());
    reply.put(b", effects ");
    reply.put(on(!ease.plain));
    reply.put(b"\r\nmagnifier ");
    reply.number(ease.zoom.into());
    reply.put(b"% on the ");
    reply.put(ease.look.name().as_bytes());
    reply.put(b", mouse keys ");
    reply.put(on(ease.keys));
    reply.put(b"\r\nreader ");
    reply.put(on(ease.reader));
    reply.put(b", voice ");
    reply.put(ease.language.code().as_bytes());
    reply.put(b", speed ");
    reply.number(ease.rate.into());
    reply.put(b"%, volume ");
    reply.number(ease.loud.into());
    reply.put(b"%");
    if !facts.sound {
        reply.put(b" (no sound device: it only writes)");
    }
    reply.put(b"\r\nscreen keyboard ");
    reply.put(ease.board.name().as_bytes());
    reply.put(b"\r\n");
    if changed.is_none() {
        reply.put(b"access theme light|dark, access contrast on|off, access sticky on|off\r\naccess accent amber|frost|pine|dusk|berry|stone, access effects on|off\r\naccess pointer 100|150|200|white|black|yellow|green|pink\r\naccess slow off|300|600|900, access bounce off|300|600|900\r\naccess filter off|red|green|blue|grey, access alerts off|flash|sound|both\r\naccess motion on|off, access edges grey|rgb|bgr\r\naccess magnify off|150|200|300|400|600|800|screen|lens|strip\r\naccess reader on|off, access keys on|off, access board on|off|auto\r\naccess voice en|tr, access speed 50-400, access volume 0-100\r\naccess tree says what the open windows are made of\r\n");
    }
}

/// `resolution`: what each screen shows and can show; `resolution 1280x720`
/// tries a size on the first and `resolution 2 1280x720`, or `off`, on the
/// second. The desktop takes it back unless it is confirmed (ADR-0436).
fn resolution_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("resolution");
    let (screen, size) = match wanted {
        [b'1', rest @ ..] if rest.first().is_none_or(|&b| b == b' ') => (0, trim(rest)),
        [b'2', rest @ ..] if rest.first().is_none_or(|&b| b == b' ') => (1, trim(rest)),
        size => (0, size),
    };
    let info = facts.screens[screen];
    let mut text = [0u8; 11];
    if size == b"off" && screen == 1 && info.size.is_some() {
        reply.action = Action::Resolution(1, None);
        return reply.put(b"second screen off\r\n");
    }
    if let Some(size) = screen_modes::parse(size).filter(|&size| info.offers(size)) {
        reply.action = Action::Resolution(screen, Some(size));
        reply.put(b"trying ");
        reply.put(screen_modes::text(size, &mut text));
        return reply.put(b": Enter keeps it, Esc goes back\r\n");
    }
    for (n, info) in facts.screens.into_iter().enumerate() {
        reply.put(b"screen ");
        reply.number(n as u64 + 1);
        reply.put(b": ");
        match info.size {
            Some(size) => reply.put(screen_modes::text(size, &mut text)),
            None => reply.put(if info.offered != 0 { b"off" } else { b"none" }),
        }
        if info.offered == 0 {
            reply.put(if info.size.is_some() { b", set by the firmware\r\n" } else { b"\r\n" });
            continue;
        }
        reply.put(b", of");
        for mode in info.modes() {
            reply.put(b" ");
            reply.put(screen_modes::text(mode, &mut text));
        }
        reply.put(b"\r\n");
    }
}

/// `date`: the day and time here; `date zone +03:00` says where here is
/// (ADR-0433).
fn date_command(wanted: &[u8], facts: Facts, reply: &mut Reply) {
    reply.ran = Some("date");
    let zone = match wanted.strip_prefix(b"zone") {
        Some(zone) => {
            let zone = parse_zone(trim(zone));
            if let Some(zone) = zone {
                reply.action = Action::Zone(zone);
            }
            zone
        }
        None => wanted.is_empty().then_some(facts.zone),
    };
    let Some(zone) = zone else {
        return reply.put(b"date, or date zone +HH:MM east or -HH:MM west of UTC\r\n");
    };
    let here = facts.unix.map(|unix| local(unix, zone));
    let Some((here, civil)) = here.and_then(|here| Some((here, Civil::at(here)?))) else {
        return reply.put(b"this machine has no clock that keeps time\r\n");
    };
    let mut text = [0u8; 19];
    civil.text(&mut text);
    reply.put(WEEKDAYS[weekday(here)].as_bytes());
    reply.put(b" ");
    reply.put(&text);
    reply.put(b" ");
    reply.put(&zone_text(zone));
    reply.put(b"\r\n");
}

/// How a Ring 3 process ended (ADR-0340, ADR-0341).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunEnd {
    /// It exited with this status.
    Exited(u32),
    /// The CPU raised this exception while it ran.
    Fault { vector: u8, rip: u64 },
    /// It was ended from the desktop.
    Killed,
    /// A trap frame that was not its own.
    BadFrame,
    /// The CPU it was running on stopped answering (ADR-0367).
    CpuLost,
}

/// Where a process stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcState {
    Ready,
    Sleeping,
    Ended(RunEnd),
}

/// A process's name: a program's, or the file it was loaded from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcName {
    bytes: [u8; 16],
    len: usize,
}

impl ProcName {
    /// `name`, cut to 16 bytes at a character boundary.
    pub fn new(name: &str) -> Self {
        let mut len = name.len().min(16);
        while !name.is_char_boundary(len) {
            len -= 1;
        }
        let mut bytes = [0; 16];
        bytes[..len].copy_from_slice(&name.as_bytes()[..len]);
        Self { bytes, len }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("?")
    }
}

/// One process, as `ps`, WolfMonitor and the end report show it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcInfo {
    pub pid: u64,
    pub name: ProcName,
    pub state: ProcState,
    /// Clock ticks (10 ms) it ran at CPL3.
    pub ticks: u64,
    pub syscalls: u64,
    /// Frames it holds, or, once ended, the frames it gave back.
    pub frames: usize,
    pub priority: Priority,
    /// The CPU it runs on now, the CPUs it may run on (bit per CPU) and
    /// how many times it moved (ADR-0361, ADR-0365).
    pub cpu: usize,
    pub affinity: u64,
    pub migrations: u32,
}
impl ProcInfo {
    /// It ended by itself, well or not, and was not stopped.
    pub fn exited(&self) -> bool {
        matches!(self.state, ProcState::Ended(RunEnd::Exited(_)))
    }
}

/// How much of the CPU a process gets (ADR-0346): the slices it runs in
/// a row in each round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Low,
    Normal,
    High,
}

impl Priority {
    pub fn weight(self) -> u8 {
        match self {
            Priority::Low => 1,
            Priority::Normal => 2,
            Priority::High => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
        }
    }

    pub fn parse(word: &[u8]) -> Option<Self> {
        match word {
            b"low" => Some(Priority::Low),
            b"normal" => Some(Priority::Normal),
            b"high" => Some(Priority::High),
            _ => None,
        }
    }
}

/// A package command (ADR-0417); paths are already resolved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageOp<'a> {
    List,
    Info(&'a str),
    Install { path: &'a str, unverified: bool },
    Remove(&'a str),
    /// Whose packages the person trusts, and changes of that (ADR-0536).
    Publishers,
    Trust(&'a str),
    Distrust(&'a str),
}

/// What the user wants of Bluetooth. Devices are counted from 1, as they are
/// listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BluetoothAsk {
    List,
    /// Look for keyboards and mice for a while.
    Find,
    Pair(usize),
    Forget(usize),
}

impl BluetoothAsk {
    fn parse(words: &[u8]) -> Option<Self> {
        if words.is_empty() {
            return Some(Self::List);
        }
        if words == b"find" {
            return Some(Self::Find);
        }
        let (verb, number) = words.split_at(words.iter().position(|&b| b == b' ')?);
        let number = core::str::from_utf8(trim(number)).ok()?.parse().ok().filter(|&number| number != 0)?;
        match verb {
            b"pair" => Some(Self::Pair(number)),
            b"forget" => Some(Self::Forget(number)),
            _ => None,
        }
    }
}

/// The kernel's processes, as the shell and the desk use them.
pub trait Processes {
    /// Start the named built-in program; its pid. `args` are its
    /// arguments, each ended by a NUL.
    fn spawn(&mut self, name: &str, args: &[u8]) -> Result<u64, &'static str>;
    /// Start the ELF file at `path` on `volume`, named `name`.
    fn spawn_file(&mut self, name: &str, path: &str, volume: &mut dyn Volume, args: &[u8]) -> Result<u64, &'static str>;
    /// A built-in program's ELF image, for `install`.
    fn image(&self, name: &str) -> Option<&'static [u8]>;
    fn kill(&mut self, pid: u64) -> Result<(), &'static str>;
    /// How much of the CPU `pid` gets from now on (ADR-0346).
    fn set_priority(&mut self, pid: u64, priority: Priority) -> Result<(), &'static str>;
    /// Each process that has not been reported as ended.
    fn each(&mut self, each: &mut dyn FnMut(&ProcInfo));
    /// Clock ticks so far and how many of them each processor spent
    /// running programs (ADR-0360), for WolfMonitor. `None` where the
    /// processors are not counted.
    fn cores(&mut self) -> Option<CoreTicks> {
        None
    }
    /// Which CPUs `pid` may run on from now on, bit per CPU (ADR-0365).
    fn set_affinity(&mut self, _pid: u64, _mask: u64) -> Result<(), &'static str> {
        Err("no processes on this desktop")
    }
    /// What drives a screen, for `gpu`; without a name where there is none.
    fn gpu(&mut self, _screen: usize) -> Report {
        Report::default()
    }
    /// How often the desktop changed on the screens, and the microseconds
    /// that took.
    fn painted(&mut self) -> (u64, u64) {
        (0, 0)
    }
    /// What each processor is doing, for `smp` and WolfMonitor's second
    /// page (ADR-0366). `None` where there is nothing to show.
    fn smp(&mut self) -> Option<SmpReport> {
        None
    }
    /// Explicit trusted desktop consent for one live, verified PID.
    fn microphone(&mut self, _pid: u64, _allow: bool) -> Result<(), &'static str> {
        Err("microphone consent unavailable")
    }
    /// The same for the camera (ADR-0486).
    fn camera(&mut self, _pid: u64, _allow: bool) -> Result<(), &'static str> {
        Err("camera consent unavailable")
    }
    /// The program that sees through the camera now.
    fn watching(&mut self) -> Option<u64> {
        None
    }
    /// The devices there are; how many, which can be more than are
    /// given.
    fn devices(&mut self, _each: &mut dyn FnMut(&DeviceInfo)) -> usize {
        0
    }
    /// How the processors' speed is set, and what it is (ADR-0488), a line
    /// each and in at most 33 columns.
    fn speeds(&mut self, _line: &mut dyn FnMut(core::fmt::Arguments<'_>)) {}
    /// What the processors use, in mW, and what about went to a program since
    /// it began, in mJ (ADR-0511). None where nothing measures it.
    fn watts(&mut self) -> Option<u32> {
        None
    }
    fn joules(&mut self, _pid: u64) -> Option<u64> {
        None
    }
    /// What the machine says of its power and temperature (ADR-0478).
    fn sensors(&mut self) -> Readings {
        Readings::default()
    }
    /// Bluetooth's keyboards and mice (ADR-0484); what there is to say of
    /// it goes to `out`, a line each.
    fn bluetooth(&mut self, _ask: BluetoothAsk, _out: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> Result<(), &'static str> {
        Err("there is no Bluetooth adapter")
    }
    /// How Bluetooth is, for WolfMonitor's page (ADR-0554); None without an
    /// adapter.
    fn radio(&mut self) -> Option<wolfos_model::bluetooth_page::Now> {
        None
    }
    /// Switch a device off that nothing uses, or reset it first (ADR-0470).
    fn stop_device(&mut self, _at: DevicePlace, _reset: bool) -> Result<(), &'static str> {
        Err("unavailable")
    }
    /// What went wrong with devices, the oldest first.
    fn troubles(&mut self, _each: &mut dyn FnMut(&Trouble)) {}
    /// Every program's connection, and the network; None without a device.
    fn network(&mut self, _each: &mut dyn FnMut(&NetConnection)) -> Option<NetInfo> {
        None
    }
    /// What the user decided about the network for good: `change` reads it,
    /// and if it says so what it made of it holds from now on.
    fn net_policy(&mut self, _change: &mut dyn FnMut(&mut Policy) -> bool) {}
    /// Let a program use the network, or no longer, or be called as well.
    fn allow_network(&mut self, _pid: u64, _consent: NetConsent) -> Result<(), &'static str> {
        Err("network consent unavailable")
    }
    /// Every open audio stream; whether there is an audio device.
    fn sounds(&mut self, _each: &mut dyn FnMut(&SoundInfo)) -> bool {
        false
    }
    /// Change one live program's own volume, under the master volume.
    fn set_sound(&mut self, _pid: u64, _change: SoundChange) -> Result<(), &'static str> {
        Err("no processes on this desktop")
    }
    /// What a program asks of the person (ADR-0536) without them: it is
    /// allowed already (0), or cannot be (an errno). None if they decide.
    fn may(&mut self, _pid: u64, _program: &str, _kind: questions::Kind) -> Option<i64> {
        Some(questions::EPERM)
    }
    /// What the person is to know of the package at `path`, or of the one of
    /// that name that is installed; an errno if there is nothing to ask.
    fn package_told(&mut self, _kind: questions::Kind, _path: &str, _volume: &mut dyn Volume) -> Result<questions::Package, i64> {
        Err(questions::EPERM)
    }
    /// The person was asked.
    fn asked(&mut self, _question: &Question) {}
    /// The person answered: do what they allowed. `path` is where the package
    /// is. 0 or an errno, for the program.
    fn answered(&mut self, _question: &Question, _yes: bool, _path: &str, _volume: &mut dyn Volume) -> i64 {
        questions::EPERM
    }
    /// Run a package command on `volume`; what it did goes to `out`.
    fn package(&mut self, _op: PackageOp, _volume: &mut dyn Volume, _out: &mut dyn FnMut(&[u8])) -> Result<(), &'static str> {
        Err("no package manager on this desktop")
    }
}

/// `net on`, `off`, `apps`, `app`, `rules` and `rule` (ADR-0464): what holds
/// for good. False if `line` is none of them, or not one of them in full.
#[inline(never)]
fn net_policy_command(line: &str, reply: &mut Reply, procs: &mut dyn Processes) -> bool {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim_ascii();
    // Nothing is written over what the user may still want to mend.
    const DAMAGED: &[u8] = b"network.conf cannot be read; mend it in WolfEditor, or start anew (net on)";
    let mut done: Result<bool, &[u8]> = Err(b"nothing keeps the network's rules here");
    let mut said = false;
    match (verb, rest) {
        ("on" | "off", "") => procs.net_policy(&mut |policy| {
            (policy.off, policy.damaged) = (verb == "off", false);
            done = Ok(true);
            true
        }),
        ("apps" | "rules", "") => {
            procs.net_policy(&mut |policy| {
                done = Ok(false);
                if verb == "apps" {
                    for (name, access) in policy.apps() {
                        reply.line(format_args!("  {:16} {}", name.as_str(), access.name()));
                        said = true;
                    }
                } else {
                    for (n, rule) in policy.rules().enumerate() {
                        reply.line(format_args!("{:3} {rule}", n + 1));
                        said = true;
                    }
                }
                false
            });
            if done.is_ok() && !said {
                reply.put(if verb == "apps" { b"every program asks (net allow PID)\r\n" } else { b"no rules: programs you allowed reach everything\r\n" });
            }
        }
        ("app", rest) => {
            let Some((name, access)) = rest.split_once(' ') else { return false };
            let (Some(name), Some(access)) = (Name::new(name), Access::find(access.trim_ascii())) else { return false };
            if procs.image(name.as_str()).is_none() {
                done = Err(b"no such built-in program");
            } else {
                procs.net_policy(&mut |policy| {
                    if policy.damaged { done = Err(DAMAGED); return false; }
                    done = policy.set_access(name, access).map(|()| true).map_err(|_| &b"too many programs"[..]);
                    done.is_ok()
                });
            }
        }
        ("rule", rest) => {
            let removed = rest.strip_prefix("remove ").map(|n| n.trim_ascii().parse::<usize>());
            let change = match removed {
                Some(Ok(n)) => Err(n),
                Some(Err(_)) => return false,
                None => match Rule::parse(rest) { Some(rule) => Ok(rule), None => return false },
            };
            procs.net_policy(&mut |policy| {
                if policy.damaged { done = Err(DAMAGED); return false; }
                done = match change {
                    Ok(rule) => policy.add(rule).map_err(|_| &b"there is no room for another rule"[..]),
                    Err(n) => policy.remove(n).map_err(|_| &b"there is no such rule"[..]),
                }.map(|()| true);
                done.is_ok()
            });
        }
        _ => return false,
    }
    match done {
        Ok(true) => {
            reply.action = Action::Network;
            reply.put(b"done, and kept in network.conf\r\n");
        }
        Ok(false) => {}
        Err(why) => { reply.put(b"net: "); reply.put(why); reply.put(b"\r\n"); }
    }
    true
}

struct Text { bytes: [u8; 48], length: usize }
impl core::fmt::Write for Text {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.length + text.len();
        self.bytes.get_mut(self.length..end).ok_or(core::fmt::Error)?.copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

/// The network, for `net` (ADR-0431).
#[derive(Clone, Copy)]
pub struct NetInfo {
    pub link: bool,
    pub address: Option<[u8; 4]>,
    pub gateway: Option<[u8; 4]>,
    pub dns: Option<[u8; 4]>,
    pub address6: Option<[u8; 16]>,
    pub gateway6: Option<[u8; 16]>,
    pub dns6: Option<[u8; 16]>,
    /// Bytes that came and went, with what the network needs around them.
    pub moved: (u64, u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetConsent {
    Deny,
    Allow,
    /// Also be called by others of this network, or by everybody.
    Serve,
    ServeAll,
}

#[derive(Clone, Copy)]
pub enum NetState {
    Connecting,
    Open,
    Finished,
    Failed,
}

/// One program's connection.
#[derive(Clone, Copy)]
pub struct NetConnection {
    pub pid: u64,
    pub state: NetState,
    /// Bytes the other side has not acknowledged.
    pub unsent: usize,
}

/// One program's open audio stream, for `sound` (ADR-0425).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SoundInfo {
    pub pid: u64,
    pub recording: bool,
    /// Bytes waiting in its queue; 192 are a millisecond.
    pub queued: usize,
    /// Times it ran dry, or lost what it did not read in time.
    pub xruns: u32,
    pub volume: u8,
    pub muted: bool,
}

/// What `sound PID ...` changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SoundChange {
    Volume(u8),
    Mute(bool),
}

/// How a processor stands with the desktop (ADR-0366).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CoreState {
    /// Not there.
    #[default]
    Absent,
    /// The boot processor: the desktop, and programs when no AP takes them.
    Boot,
    /// An AP that runs programs.
    Online,
    /// An AP the desktop does not use.
    Parked,
    /// An AP that stopped answering: it gets no more work (ADR-0367).
    Quarantined,
}

impl CoreState {
    pub fn name(self) -> &'static str {
        match self {
            CoreState::Absent => "-",
            CoreState::Boot => "boot",
            CoreState::Online => "online",
            CoreState::Parked => "parked",
            CoreState::Quarantined => "fault",
        }
    }
}

/// One processor over the balancer's last window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CoreReport {
    pub state: CoreState,
    /// Programs placed on it that are ready or running.
    pub runnable: u8,
    /// Percent of the window spent running programs.
    pub busy: u8,
    /// Ready programs waiting there, percent of the window (ADR-0364).
    pub waiting: u16,
}

/// The processors and what moved between them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SmpReport {
    pub cores: [CoreReport; CORES],
    pub moves: u64,
    pub recalls: u64,
    /// Retirement TLB rounds completed and the acknowledgements they took.
    pub rounds: u64,
    pub acks: u64,
    /// How the TLB is kept (ADR-0368) and the FPU state saved (ADR-0369).
    pub tlb: &'static str,
    pub fpu: &'static str,
    /// Slices that kept their program's TLB entries, and those that
    /// dropped them first (PCID only).
    pub warm: u64,
    pub cold: u64,
}

/// Processors WolfMonitor shows: the boot processor, then up to fifteen
/// that run programs (ADR-0360, ADR-0363).
pub const CORES: usize = 16;

/// Clock ticks so far, and each processor's ticks spent running programs:
/// `None` for one that is not running programs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoreTicks {
    pub clock: u64,
    pub busy: [Option<u64>; CORES],
}

/// No processes: `run` says so. Tests of the shell and desk run without.
pub struct NoProcesses;

impl Processes for NoProcesses {
    fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> {
        Err("no processes on this desktop")
    }
    fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn Volume, _: &[u8]) -> Result<u64, &'static str> {
        Err("no processes on this desktop")
    }
    fn image(&self, _: &str) -> Option<&'static [u8]> {
        None
    }
    fn kill(&mut self, _: u64) -> Result<(), &'static str> {
        Err("no such process")
    }
    fn set_priority(&mut self, _: u64, _: Priority) -> Result<(), &'static str> {
        Err("no such process")
    }
    fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
}

/// The programs `run` can start: name and a few words about it.
pub type Programs = &'static [(&'static str, &'static str)];

pub use wolfos_model::key_layouts::KeyLayout;

/// The longest path the shell builds, in bytes.
pub const PATH: usize = 256;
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
    /// The program that shows or runs the file `path`.
    fn program_for(&mut self, path: &str) -> Option<&'static str> {
        shown_by(path.rsplit('/').next().unwrap_or(path))
    }
    /// Whether the editor may create or replace this path.
    fn writable(&mut self, _path: &str) -> bool { true }
    fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, &'static [u8]>;
    /// Create or replace the file `path` with `data`.
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), &'static [u8]>;
    fn make_folder(&mut self, path: &str) -> Result<(), &'static [u8]>;
    fn remove(&mut self, path: &str) -> Result<(), &'static [u8]>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]>;
    fn copy(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]>;
    /// Move `path` to the trash (ADR-0489).
    fn trash(&mut self, _path: &str) -> Result<(), &'static [u8]> {
        Err(b"no_trash")
    }
    /// Put `name` from the trash back where it was.
    fn put_back(&mut self, _name: &str) -> Result<(), &'static [u8]> {
        Err(b"no_trash")
    }
    /// Give `each` the names in the trash, and where they were if that is known.
    fn trashed(&mut self, _each: &mut dyn FnMut(&str, Option<&str>)) {}
    /// Whether what the TPM knows of this start stands for all that ran
    /// before this kernel, or why not (ADR-0539).
    fn start_is_measured(&mut self) -> Result<(), &'static [u8]> {
        Err(b"no_disk")
    }
    /// Begin to delete for good what is in the trash.
    fn empty_trash(&mut self) -> Result<(), &'static [u8]> {
        Err(b"no_trash")
    }
    /// Whether these need not wait for the disk.
    fn trash_ready(&mut self) -> bool {
        true
    }
    /// Give `each` who uses the machine, and whether that is who is here
    /// (ADR-0531). The owner is the first.
    fn people(&mut self, _each: &mut dyn FnMut(&str, bool)) {}
    /// Change who uses it.
    fn change_people(&mut self, _change: PeopleChange, _name: &str) -> Result<(), &'static [u8]> {
        Err(b"no_disk")
    }
    /// How the files of whoever is here are kept (ADR-0534).
    fn sealing(&mut self) -> Kind {
        Kind::Open
    }
    /// Where the files live (ADR-0342).
    fn storage(&mut self) -> Storage {
        Storage::default()
    }
    /// Whether reading `path`, or with `copies` copying it, would not wait for
    /// the disk (ADR-0481). If not, it is on its way: ask again.
    fn ready(&mut self, _path: &str, _copies: bool) -> bool {
        true
    }
    /// Make the waiting blank disk the volume; its size in KiB.
    fn format_spare(&mut self) -> Result<u64, &'static [u8]> {
        Err(b"no_disk")
    }
    /// Make the waiting blank disk start WolfOS and hold the volume; its
    /// size in KiB (ADR-0437).
    fn install_system(&mut self) -> Result<u64, &'static [u8]> {
        Err(b"no_disk")
    }
    /// Give the installed disk the kernel that runs now.
    fn update_system(&mut self) -> Result<Installed, &'static [u8]> {
        Err(b"no_disk")
    }
    /// Let the installed disk start its previous kernel again.
    fn rollback_system(&mut self) -> Result<Installed, &'static [u8]> {
        Err(b"no_disk")
    }
    /// Start the installed disk through this medium's WolfStart, with the
    /// keys it trusts (ADR-0459).
    fn trust_medium(&mut self) -> Result<Installed, &'static [u8]> {
        Err(b"no_disk")
    }
    /// Whether each kernel on the installed disk is whole, given to `each`
    /// by its slot, the one that starts first.
    fn check_system(&mut self, _each: &mut dyn FnMut(Slot, bool)) -> Result<(), &'static [u8]> {
        Ok(())
    }
    /// Whether every change is on the disk, or never will be: `settle` does
    /// not wait then. If not, ask again (ADR-0482).
    fn settled(&mut self) -> bool {
        true
    }
    /// Whether `check` and `check_system` have their answer. If not, ask again
    /// (ADR-0483).
    fn checked(&mut self) -> bool {
        true
    }
    /// Let go of the disk, so that it can be taken out.
    fn eject(&mut self) -> Result<(), &'static [u8]> {
        Err(b"no_disk")
    }
    /// Wait until every change is on the disk.
    fn settle(&mut self) -> Result<(), &'static [u8]> {
        Ok(())
    }
    /// Read every file against its checksum, giving `bad` the path of each
    /// that fails and why: how many files, their bytes, and how many failed.
    fn check(&mut self, _bad: &mut dyn FnMut(&str, &'static [u8])) -> Result<(u32, u64, u32), &'static [u8]> {
        Err(b"no_volume")
    }
}

/// What the owner does about who uses the machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeopleChange {
    Add,
    Remove,
    /// The owner's own name.
    Call,
}

/// Where the shell's files live, for `disk`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Storage {
    /// On a persistent disk, not the RAM disk.
    pub persistent: bool,
    /// The volume's size.
    pub kib: u64,
    /// A disk found at boot and not yet a WolfFS volume: its sectors.
    pub spare_sectors: Option<u64>,
    /// How far what it was given has come.
    pub progress: Progress,
    /// What the disk starts, if WolfOS is installed on it: `Err` if its
    /// start-up files make no sense.
    pub system: Option<Result<Installed, &'static [u8]>>,
}

/// The kernels of an installed disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Installed {
    /// The one it starts.
    pub active: Slot,
    /// Whether the other one is kept as the previous version.
    pub previous: bool,
    /// The one it starts has not proven itself yet.
    pub trial: bool,
    /// The other one was given up: it did not start, or was refused.
    pub gave_up: bool,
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

    /// One line of text; what does not fit is cut as with `put`.
    fn line(&mut self, text: core::fmt::Arguments<'_>) {
        self.put_fmt(text);
        self.put(b"\r\n");
    }

    fn put_fmt(&mut self, text: core::fmt::Arguments<'_>) {
        struct Put<'a>(&'a mut Reply);
        impl core::fmt::Write for Put<'_> {
            fn write_str(&mut self, text: &str) -> core::fmt::Result {
                self.0.put(text.as_bytes());
                Ok(())
            }
        }
        let _ = core::fmt::Write::write_fmt(&mut Put(self), text);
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

    /// `net`: the address and every program's connections.
    fn network(&mut self, procs: &mut dyn Processes) {
        let mut any = false;
        let network = procs.network(&mut |c| {
            if !any {
                self.put(b"  PID CONNECTION  UNSENT\r\n");
            }
            any = true;
            self.put(b"  ");
            self.padded(c.pid, 3);
            self.put(match c.state {
                NetState::Connecting => b" connecting",
                NetState::Open => b" open      ",
                NetState::Finished => b" finished  ",
                NetState::Failed => b" failed    ",
            });
            self.padded(c.unsent as u64, 8);
            self.put(b"\r\n");
        });
        let (mut off, mut damaged) = (false, false);
        procs.net_policy(&mut |policy| {
            (off, damaged) = (policy.off, policy.damaged);
            false
        });
        if damaged {
            self.put(b"network.conf cannot be read, so its rules are not known:\r\n");
        }
        if off {
            return self.put(b"the network is switched off (net on)\r\n");
        }
        let Some(network) = network else {
            return self.put(b"no network device; everything else works without one\r\n");
        };
        if !network.link {
            return self.put(b"the cable is unplugged\r\n");
        }
        use core::net::IpAddr;
        let four = [network.address, network.gateway, network.dns].map(|ip| ip.map(IpAddr::from));
        let six = [network.address6, network.gateway6, network.dns6].map(|ip| ip.map(IpAddr::from));
        if four[0].is_none() && six[0].is_none() {
            return self.put(b"waiting for an address\r\n");
        }
        for line in [four, six] {
            if line[0].is_none() { continue }
            for (name, ip) in [&b"address "[..], b", gateway ", b", dns "].into_iter().zip(line) {
                if let Some(ip) = ip {
                    self.put(name);
                    // The longest address is 45 letters; none is cut.
                    let mut text = Text { bytes: [0; 48], length: 0 };
                    let _ = core::fmt::Write::write_fmt(&mut text, format_args!("{ip}"));
                    self.put(&text.bytes[..text.length]);
                }
            }
            self.put(b"\r\n");
        }
    }

    /// `00:02.0 8086:10d3 Ethernet                  82574L, held`, or
    /// `usb1.2 0627:0001 keyboard, QEMU USB Keyboard, in use`.
    fn device(&mut self, device: &DeviceInfo) {
        self.put_fmt(format_args!("{} ", device.at));
        if let Some((vendor, id)) = device.ids {
            self.put_fmt(format_args!("{vendor:04x}:{id:04x} "));
        }
        if device.dma.is_some() {
            self.put_fmt(format_args!("{:26}", device.kind));
        } else {
            self.put_fmt(format_args!("{}, ", device.kind));
            if !device.name.as_str().is_empty() {
                self.put_fmt(format_args!("{}, ", device.name.as_str()));
            }
        }
        self.put_fmt(format_args!("{}", Spaced(device.support)));
        // Bridges carry the transfers of others.
        if let Some(dma @ (Dma::On | Dma::Isolated)) = device.dma
            && !device.system
        {
            self.put(b", DMA ");
            self.put(dma.label().as_bytes());
        }
        self.put(b"\r\n");
    }

    /// A CPU mask in hexadecimal, as short as it can be: `0x6`.
    fn mask(&mut self, value: u64) {
        let mut digits = [0u8; 16];
        let mut at = digits.len();
        let mut rest = value;
        loop {
            at -= 1;
            digits[at] = b"0123456789abcdef"[(rest & 0xf) as usize];
            rest >>= 4;
            if rest == 0 {
                break;
            }
        }
        self.put(b"0x");
        self.put(&digits[at..]);
    }

    /// `value` right-aligned in `width` columns.
    fn padded(&mut self, value: u64, width: usize) {
        let mut digits = 1;
        let mut rest = value / 10;
        while rest > 0 {
            digits += 1;
            rest /= 10;
        }
        for _ in digits..width {
            self.put(b" ");
        }
        self.number(value);
    }

    /// What an installed disk starts.
    fn installed(&mut self, system: Installed) {
        self.put(b"the disk starts WolfOS from slot ");
        self.put(system.active.name().as_bytes());
        if system.previous {
            self.put(b"; the previous version\r\nis kept in slot ");
            self.put(system.active.other().name().as_bytes());
            self.put(b" and in the start-up menu");
        }
        if system.trial {
            self.put(b".\r\nit is on trial until it has run for half a minute; if it fails, the\r\nprevious version starts by itself");
        } else if system.gave_up {
            self.put(b".\r\nthe one in slot ");
            self.put(system.active.other().name().as_bytes());
            self.put(b" did not start and is not used");
        }
        self.put(b"\r\n");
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
    line: Line<LINE>,
    /// What Ctrl-C or Ctrl-X took from the line, for the clipboard.
    copied: Option<Line<LINE>>,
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
    /// The newest first, each with a NUL after it.
    history: [u8; HISTORY_BYTES],
    history_count: usize,
    /// Zero is the editable draft, one is newest history, and so on.
    history_pos: usize,
    draft: Line<LINE>,
    /// The working folder file commands start from.
    cwd: Path,
    /// The file `edit` asked WolfEditor to open.
    edit: Path,
    programs: Programs,
    /// The process the prompt waits for.
    foreground: Option<u64>,
    /// The last key was Tab.
    tabbed: bool,
    /// The line was entered, and runs once what it reads is in memory.
    parked: bool,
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
            line: Line::EMPTY, copied: None, overflow: false, invalid: false,
            pending: [0; 4], pending_len: 0, pending_need: 0,
            escape: Escape::No, escape_params: [0; 5], escape_len: 0,
            history: [0; HISTORY_BYTES], history_count: 0,
            history_pos: 0, draft: Line::EMPTY,
            cwd: Path::ROOT, edit: Path::ROOT, programs: &[], foreground: None, tabbed: false, parked: false,
        }
    }

    /// Begin anew beside `other`: with the same programs, in its folder.
    pub fn begin_beside(&mut self, other: &Self) {
        *self = Self::new();
        (self.programs, self.cwd) = (other.programs, other.cwd);
    }

    /// The last name of the working folder, `/` for the root.
    pub fn folder(&self) -> &str {
        self.cwd.as_str().rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or("/")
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

    pub fn programs(&self) -> Programs {
        self.programs
    }

    /// The process the prompt waits for, if any.
    pub fn foreground(&self) -> Option<u64> {
        self.foreground
    }

    /// Output a process wrote, newlines as the terminal wants them.
    pub fn output(&self, bytes: &[u8], dropped: bool) -> Reply {
        let mut reply = Reply::new();
        // UTF-8 goes as it is, as one write may end within a character: the
        // terminal reads it and marks what is none.
        for byte in bytes {
            match byte {
                b'\n' => reply.put(b"\r\n"),
                0x20..=0x7e | 0x80.. => reply.put(&[*byte]),
                _ => reply.put("\u{fffd}".as_bytes()),
            }
        }
        if dropped {
            reply.put(b"(output was dropped)\r\n");
        }
        reply
    }

    /// Start built-in program `name` in the background to show the file at
    /// `path` on the volume (ADR-0444), and say so.
    pub fn show_file(&self, name: &'static str, path: &str, procs: &mut dyn Processes) -> Reply {
        // One argument: the path from the root, and a NUL.
        let mut args = [0u8; PATH + 2];
        args[0] = b'/';
        let started = match args.get_mut(1..1 + path.len()) {
            Some(room) if path.len() <= PATH => {
                room.copy_from_slice(path.as_bytes());
                procs.spawn(name, &args[..path.len() + 2])
            }
            _ => Err("path too long"),
        };
        Self::began(name, started)
    }

    /// The same with a program in /apps, which somebody chose for such files
    /// (ADR-0627). It has what every program there has, and the path to ask by.
    pub fn show_file_with(&self, name: &str, path: &str, volume: &mut dyn Volume, procs: &mut dyn Processes) -> Reply {
        let mut words = [0u8; PATH + 2];
        words[0] = b'/';
        let mut app = [0u8; PATH];
        let mut len = 0;
        for part in ["apps/", name, ".elf"] {
            if let Some(room) = app.get_mut(len..len + part.len()) {
                room.copy_from_slice(part.as_bytes());
            }
            len += part.len();
        }
        let started = match (words.get_mut(1..1 + path.len()), app.get(..len).and_then(|app| core::str::from_utf8(app).ok())) {
            (Some(room), Some(app)) if path.len() <= PATH => {
                room.copy_from_slice(path.as_bytes());
                procs.spawn_file(name, app, volume, &words[..path.len() + 2])
            }
            _ => Err("path too long"),
        };
        Self::began(name, started)
    }

    /// Start program `name` in the background, chosen in the launcher
    /// (ADR-0502): one that came with WolfOS, that file in /apps, or one that
    /// WolfLinux knows by this name.
    pub fn launch(&self, name: &str, from: From, volume: &mut dyn Volume, procs: &mut dyn Processes) -> Reply {
        let mut words = [0u8; PATH];
        let mut len = 0;
        for part in if from == From::Linux { ["--menu\0", name, "\0"] } else { ["apps/", name, ".elf"] } {
            if let Some(room) = words.get_mut(len..len + part.len()) {
                room.copy_from_slice(part.as_bytes());
                len += part.len();
            }
        }
        let started = match (from, core::str::from_utf8(&words[..len])) {
            (From::Own, _) => procs.spawn(name, &[]),
            (From::Linux, _) => procs.spawn("linux", &words[..len]),
            (From::File, Ok(path)) => procs.spawn_file(name, path, volume, &[]),
            (From::File, Err(_)) => Err("path too long"),
        };
        Self::began(name, started)
    }

    fn began(name: &str, started: Result<u64, &'static str>) -> Reply {
        let mut reply = Reply::new();
        reply.put(b"\r\n");
        match started {
            Ok(pid) => {
                reply.put(b"[");
                reply.number(pid);
                reply.put(b"] ");
                reply.put(name.as_bytes());
                reply.put(b" started\r\n");
            }
            Err(why) => {
                reply.put(name.as_bytes());
                reply.put(b": ");
                reply.put(why.as_bytes());
                reply.put(b"\r\n");
            }
        }
        reply
    }

    /// How a process ended; the prompt again if it was the foreground.
    pub fn ended(&mut self, info: &ProcInfo) -> Reply {
        let mut reply = Reply::new();
        let foreground = self.foreground == Some(info.pid);
        if !foreground {
            // A background process: its line below the one being typed.
            reply.put(b"\r\n");
        }
        reply.put(b"[");
        reply.number(info.pid);
        reply.put(b"] ");
        reply.put(info.name.as_str().as_bytes());
        reply.put(b" ");
        match info.state {
            ProcState::Ended(RunEnd::Exited(status)) => {
                reply.put(b"exited with status ");
                reply.number(u64::from(status));
            }
            ProcState::Ended(RunEnd::Fault { vector, rip }) => {
                reply.put(b"stopped by a ");
                reply.put(exception(vector));
                reply.put(b" at ");
                reply.hex(rip);
            }
            ProcState::Ended(RunEnd::Killed) => reply.put(b"was killed"),
            ProcState::Ended(RunEnd::BadFrame) => reply.put(b"stopped: a trap frame was not its own"),
            ProcState::Ended(RunEnd::CpuLost) => reply.put(b"stopped: its CPU stopped answering"),
            ProcState::Ready | ProcState::Sleeping => reply.put(b"is still running"),
        }
        reply.put(b"\r\n  ");
        reply.number(info.syscalls);
        reply.put(b" system calls, ");
        reply.number(info.ticks);
        reply.put(b" ticks at CPL3, ");
        reply.number(info.frames as u64);
        reply.put(b" frames freed\r\n");
        if foreground {
            self.foreground = None;
            reply.put(PROMPT);
        } else {
            self.redraw(&mut reply, false);
        }
        reply
    }

    /// `run`, `run NAME [&]`, `ps` and `kill PID`.
    fn process_command(
        &mut self,
        line: &[u8],
        reply: &mut Reply,
        procs: &mut dyn Processes,
        volume: &mut dyn Volume,
    ) -> bool {
        match line {
            b"disk" => {
                reply.ran = Some("disk");
                let storage = volume.storage();
                reply.put(if storage.persistent {
                    b"files: WolfFS on the persistent disk, "
                } else {
                    b"files: WolfFS on the RAM disk (lost at power off), "
                });
                reply.number(storage.kib);
                reply.put(b" KiB\r\n");
                if storage.progress.failed {
                    reply.put(b"it FAILED: nothing is written any more\r\n");
                } else if storage.progress.waits() {
                    reply.put(b"it is still writing; disk sync waits for that\r\n");
                }
                match storage.spare_sectors {
                    Some(sectors) => {
                        reply.put(b"blank disk waiting: ");
                        reply.number(sectors * 512 / 1024);
                        reply.put(b" KiB; disk install puts WolfOS and\r\nyour files on it, disk format your files alone\r\n");
                    }
                    None if !storage.persistent => reply.put(b"no persistent disk attached\r\n"),
                    None => {}
                }
                match storage.system {
                    Some(Ok(system)) => reply.installed(system),
                    Some(Err(why)) => {
                        reply.put(b"WolfOS on it: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                    None => {}
                }
                return true;
            }
            b"disk sync" => {
                match volume.settle() {
                    Ok(()) => {
                        reply.ran = Some("disk_sync");
                        reply.put(b"every change is on the disk\r\n");
                    }
                    Err(why) => {
                        reply.ran = Some("disk_sync_failed");
                        reply.put(b"disk sync: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            b"disk eject" => {
                reply.ran = Some("disk_eject");
                match volume.eject() {
                    Ok(()) => reply.put(b"every change is on the disk and nothing is written any more:\r\nit can be taken out. Start again to use it\r\n"),
                    Err(why) => {
                        reply.put(b"disk eject: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            b"disk check" => {
                reply.ran = Some("disk_check");
                // What the disk has is checked, not what waits for it.
                if let Err(why) = volume.settle() {
                    reply.ran = Some("disk_check_damaged");
                    reply.put(b"not everything reached the disk: ");
                    reply.put(why);
                    reply.put(b"\r\n");
                }
                // As many names as leave room for the sum below them.
                let mut named = 0;
                let result = volume.check(&mut |path, why| {
                    named += 1;
                    if named <= 8 {
                        reply.put(b"damaged: ");
                        reply.put(path.as_bytes());
                        reply.put(b" (");
                        reply.put(why);
                        reply.put(b")\r\n");
                    }
                });
                match result {
                    Ok((files, bytes, bad)) => {
                        if bad != 0 {
                            reply.ran = Some("disk_check_damaged");
                        }
                        reply.number(files.into());
                        reply.put(b" files read, ");
                        reply.number(bytes);
                        reply.put(b" bytes, ");
                        reply.number(bad.into());
                        reply.put(b" damaged\r\n");
                    }
                    Err(why) => {
                        reply.put(b"disk check: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                let result = volume.check_system(&mut |slot, whole| {
                    if !whole {
                        reply.ran = Some("disk_check_damaged");
                    }
                    reply.put(b"WolfOS in slot ");
                    reply.put(slot.name().as_bytes());
                    reply.put(if whole { b": whole\r\n" } else { b": damaged\r\n" });
                });
                if let Err(why) = result {
                    reply.ran = Some("disk_check_damaged");
                    reply.put(b"WolfOS on it: ");
                    reply.put(why);
                    reply.put(b"\r\n");
                }
                return true;
            }
            b"disk install" => {
                match volume.install_system() {
                    Ok(kib) => {
                        reply.ran = Some("disk_install");
                        reply.put(b"installed: this machine can start WolfOS from the disk now.\r\nYour files live there too, ");
                        reply.number(kib);
                        reply.put(b" KiB\r\n(the RAM disk's files were not copied)\r\n");
                    }
                    Err(why) => {
                        reply.ran = Some("disk_install_refused");
                        reply.put(b"disk install: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            b"disk update" | b"disk rollback" => {
                let update = line == b"disk update";
                let result = if update { volume.update_system() } else { volume.rollback_system() };
                match result {
                    Ok(system) => {
                        reply.ran = Some(if update { "disk_update" } else { "disk_rollback" });
                        reply.put(if update { b"updated. " } else { b"rolled back. " });
                        reply.installed(system);
                    }
                    Err(why) => {
                        reply.ran = Some(if update { "disk_update_refused" } else { "disk_rollback_refused" });
                        reply.put(if update { b"disk update: " } else { b"disk rollback: " });
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            b"disk trust" => {
                match volume.trust_medium() {
                    Ok(_) => {
                        reply.ran = Some("disk_trust");
                        reply.put(b"the disk starts through this medium's WolfStart now, and only\r\nkernels it accepts start: the previous version too must be one\r\n");
                    }
                    Err(why) => {
                        reply.ran = Some("disk_trust_refused");
                        reply.put(b"disk trust: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            b"disk format" => {
                reply.ran = Some("disk_format");
                match volume.format_spare() {
                    Ok(kib) => {
                        reply.put(b"formatted: files now live on the persistent disk, ");
                        reply.number(kib);
                        reply.put(b" KiB\r\n(the RAM disk's files were not copied)\r\n");
                    }
                    Err(why) => {
                        reply.put(b"disk format: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            [b'i', b'n', b's', b't', b'a', b'l', b'l', b' ', rest @ ..] => {
                reply.ran = Some("install");
                let name = trim(rest);
                let found = self.programs.iter().find(|(known, _)| known.as_bytes() == name);
                let Some(image) = found.and_then(|(known, _)| procs.image(known)) else {
                    reply.put(b"no program named ");
                    reply.put(printable(name));
                    reply.put(b"; run lists them\r\n");
                    return true;
                };
                let mut path = [0u8; 32];
                let n = {
                    let parts: [&[u8]; 3] = [b"apps/", name, b".elf"];
                    let mut at = 0;
                    for part in parts {
                        path[at..at + part.len()].copy_from_slice(part);
                        at += part.len();
                    }
                    at
                };
                let path = core::str::from_utf8(&path[..n]).unwrap_or("");
                let made = match volume.kind("apps") {
                    Some(true) => Ok(()),
                    Some(false) => Err(&b"apps is a file"[..]),
                    None => volume.make_folder("apps"),
                };
                match made.and_then(|()| volume.write(path, image)) {
                    Ok(()) => {
                        reply.put(b"installed /");
                        reply.put(path.as_bytes());
                        reply.put(b", ");
                        reply.number(image.len() as u64);
                        reply.put(b" bytes\r\n");
                    }
                    Err(why) => {
                        reply.put(b"install: ");
                        reply.put(why);
                        reply.put(b"\r\n");
                    }
                }
                return true;
            }
            [b'p', b'k', b'g', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                reply.ran = Some("pkg");
                let mut parts = words(trim(rest));
                let (verb, first, second, extra) = (parts.next(), parts.next(), parts.next(), parts.next());
                let resolved = first.and_then(|arg| self.resolve(arg));
                let op = match (verb, first, second, extra) {
                    (Some(b"list"), None, None, None) => Some(PackageOp::List),
                    (Some(b"info"), Some(_), None, None) => resolved.as_ref().map(|p| PackageOp::Info(p.as_str())),
                    (Some(b"install"), Some(_), None | Some(b"--unverified"), None) => resolved
                        .as_ref()
                        .map(|p| PackageOp::Install { path: p.as_str(), unverified: second.is_some() }),
                    (Some(b"remove"), Some(name), None, None) => core::str::from_utf8(name).ok().map(PackageOp::Remove),
                    (Some(b"publishers"), None, None, None) => Some(PackageOp::Publishers),
                    (Some(b"trust"), Some(_), None, None) => resolved.as_ref().map(|p| PackageOp::Trust(p.as_str())),
                    (Some(b"distrust"), Some(name), None, None) => core::str::from_utf8(name).ok().map(PackageOp::Distrust),
                    _ => None,
                };
                let Some(op) = op else {
                    reply.put(b"pkg list | info FILE | install FILE [--unverified] | remove NAME\r\npkg publishers | trust FILE | distrust NAME\r\n");
                    return true;
                };
                if let Err(why) = procs.package(op, volume, &mut |bytes| reply.put(bytes)) {
                    reply.put(b"pkg: ");
                    reply.put(why.as_bytes());
                    reply.put(b"\r\n");
                }
                return true;
            }
            [b'm', b'i', b'c', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                consent(reply, "mic", rest, &mut |pid, allow| procs.microphone(pid, allow));
                return true;
            }
            [b'c', b'a', b'm', b'e', b'r', b'a', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                consent(reply, "camera", rest, &mut |pid, allow| procs.camera(pid, allow));
                return true;
            }
            b"sensors" => {
                reply.ran = Some("sensors");
                let any = sensor_lines(&procs.sensors(), &mut |text| reply.line(text));
                if !any {
                    reply.put(b"this machine tells of no battery, temperature or fan\r\n");
                }
                return true;
            }
            [b'b', b'l', b'u', b'e', b't', b'o', b'o', b't', b'h', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                reply.ran = Some("bluetooth");
                let done = match BluetoothAsk::parse(trim(rest)) {
                    Some(ask) => procs.bluetooth(ask, &mut |text| reply.line(text)),
                    None => Err("find | pair N | forget N"),
                };
                if let Err(why) = done {
                    reply.line(format_args!("bluetooth: {why}"));
                }
                return true;
            }
            [b'd', b'e', b'v', b'i', b'c', b'e', b's', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                reply.ran = Some("devices");
                let mut parts = words(trim(rest));
                if let (Some(verb @ (b"stop" | b"reset")), Some(at), None) = (parts.next(), parts.next().and_then(DevicePlace::parse), parts.next()) {
                    let reset = verb == b"reset";
                    match procs.stop_device(at, reset) {
                        Ok(()) => reply.put(match (at, reset) {
                            (DevicePlace::Usb(_), true) => &b"it is looked at anew\r\n"[..],
                            (_, true) => b"reset and switched off\r\n",
                            _ => b"switched off: it can be taken out\r\n",
                        }),
                        Err(why) => {
                            reply.put(b"devices: ");
                            reply.put(why.as_bytes());
                            reply.put(b"\r\n");
                        }
                    }
                    return true;
                }
                if trim(rest) == b"errors" {
                    let mut any = false;
                    procs.troubles(&mut |trouble| {
                        any = true;
                        let Trouble { second, what, why, times } = trouble;
                        reply.put_fmt(format_args!("{:4}:{:02}  {what}: ", second / 60, second % 60));
                        reply.put_fmt(format_args!("{}", Spaced(why)));
                        if *times > 1 {
                            reply.put_fmt(format_args!(", {times} times"));
                        }
                        reply.put(b"\r\n");
                    });
                    if !any {
                        reply.put(b"no device had trouble\r\n");
                    }
                    return true;
                }
                let page = match trim(rest) {
                    b"" => Some(1),
                    text => core::str::from_utf8(text).ok().and_then(|t| t.parse::<usize>().ok()).filter(|&p| p != 0),
                };
                let Some(page) = page else {
                    reply.put(b"devices [PAGE] | devices errors\r\ndevices stop|reset BB:DD.F|usbN[.N]\r\n");
                    return true;
                };
                let first = (page - 1).saturating_mul(DEVICES_PER_PAGE);
                let mut listed = 0;
                let total = procs.devices(&mut |device| {
                    if (first..first.saturating_add(DEVICES_PER_PAGE)).contains(&listed) {
                        reply.device(device);
                    }
                    listed += 1;
                });
                if total == 0 || first >= listed {
                    reply.put(b"no devices here\r\n");
                } else if first + DEVICES_PER_PAGE < listed {
                    reply.put(b"more: devices ");
                    reply.number(page as u64 + 1);
                    reply.put(b"\r\n");
                } else if listed < total {
                    reply.number((total - listed) as u64);
                    reply.put(b" more were found and are not listed\r\n");
                }
                return true;
            }
            [b's', b'o', b'u', b'n', b'd', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                reply.ran = Some("sound");
                let mut parts = words(trim(rest));
                let (pid, change, extra) = (parts.next(), parts.next(), parts.next());
                let number = |part: Option<&[u8]>| part.and_then(|p| core::str::from_utf8(p).ok()?.parse::<u64>().ok());
                let wanted = match change {
                    Some(b"mute") => Some(SoundChange::Mute(true)),
                    Some(b"unmute") => Some(SoundChange::Mute(false)),
                    other => number(other).filter(|&v| v <= 100).map(|v| SoundChange::Volume(v as u8)),
                };
                match (pid, number(pid).filter(|&p| p != 0), wanted, extra) {
                    (None, ..) => {
                        let mut any = false;
                        let device = procs.sounds(&mut |s| {
                            if !any {
                                reply.put(b"  PID STREAM  VOLUME  QUEUED ms  LOST\r\n");
                            }
                            any = true;
                            reply.put(b"  ");
                            reply.padded(s.pid, 3);
                            reply.put(if s.recording { b" record  " } else { b" play    " });
                            if s.muted { reply.put(b" muted") } else { reply.padded(s.volume.into(), 6) }
                            reply.padded(s.queued as u64 / 192, 11);
                            reply.padded(s.xruns.into(), 6);
                            reply.put(b"\r\n");
                        });
                        if !any {
                            reply.put(if device { b"no program plays or records\r\n" } else { b"no audio device\r\n" });
                        }
                    }
                    (_, Some(pid), Some(wanted), None) => match procs.set_sound(pid, wanted) {
                        Ok(()) => {
                            reply.put(b"sound of PID ");
                            reply.number(pid);
                            match wanted {
                                SoundChange::Volume(v) => { reply.put(b": volume "); reply.number(v.into()); }
                                SoundChange::Mute(on) => reply.put(if on { b": muted" } else { b": unmuted" }),
                            }
                            reply.put(b"\r\n");
                        }
                        Err(why) => { reply.put(b"sound: "); reply.put(why.as_bytes()); reply.put(b"\r\n"); }
                    },
                    _ => reply.put(b"sound | sound PID 0-100 | sound PID mute | unmute\r\n"),
                }
                return true;
            }
            [b'n', b'e', b't', rest @ ..] if rest.is_empty() || rest[0] == b' ' => {
                reply.ran = Some("net");
                if net_policy_command(core::str::from_utf8(trim(rest)).unwrap_or("?"), reply, procs) {
                    return true;
                }
                let mut parts = words(trim(rest));
                let (verb, pid, extra) = (parts.next(), parts.next(), parts.next());
                let pid = pid.and_then(|p| core::str::from_utf8(p).ok()?.parse::<u64>().ok()).filter(|&p| p != 0 && parts.next().is_none());
                match (verb, pid, extra) {
                    (None, ..) => {
                        reply.network(procs);
                        reply.put(b"net help tells of the switch, apps and rules\r\n");
                    }
                    (Some(verb @ (b"allow" | b"deny" | b"serve")), Some(pid), None) | (Some(verb @ b"serve"), Some(pid), Some(b"all")) => {
                        let (consent, said): (_, &[u8]) = match (verb, extra) {
                            (b"allow", _) => (NetConsent::Allow, b"network allowed for PID "),
                            (b"deny", _) => (NetConsent::Deny, b"network denied to PID "),
                            (_, None) => (NetConsent::Serve, b"this network may call PID "),
                            _ => (NetConsent::ServeAll, b"everybody may call PID "),
                        };
                        match procs.allow_network(pid, consent) {
                            Ok(()) => {
                                reply.put(said);
                                reply.number(pid);
                                reply.put(b" (until exit or a change)\r\n");
                            }
                            Err(why) => { reply.put(b"net: "); reply.put(why.as_bytes()); reply.put(b"\r\n"); }
                        }
                    }
                    _ => reply.put(b"net | net allow PID | net deny PID | net serve PID [all]\r\n  (verified built-in only)\r\nnet on | off | apps | app NAME ask|allow|serve|serve-all|block\r\nnet rules | rule block|allow [in|out] ADDRESS[/BITS]|any [PORT]\r\n  [for NAME] | rule remove NUMBER\r\n"),
                }
                return true;
            }
            b"ps" => {
                reply.ran = Some("ps");
                reply.put(b"  PID NAME     STATE      CPU  CALLS PRIORITY\r\n");
                let mut any = false;
                procs.each(&mut |info| {
                    any = true;
                    reply.put(b"  ");
                    reply.padded(info.pid, 3);
                    reply.put(b" ");
                    reply.put(info.name.as_str().as_bytes());
                    for _ in info.name.as_str().len()..9 {
                        reply.put(b" ");
                    }
                    reply.put(match info.state {
                        ProcState::Ready => b"ready     ",
                        ProcState::Sleeping => b"sleeping  ",
                        ProcState::Ended(_) => b"ended     ",
                    });
                    reply.padded(info.ticks, 4);
                    reply.put(b" ");
                    reply.padded(info.syscalls, 6);
                    reply.put(b" ");
                    reply.put(info.priority.name().as_bytes());
                    reply.put(b"\r\n");
                });
                if !any {
                    reply.put(b"  (no processes)\r\n");
                }
                return true;
            }
            b"gpu" => {
                reply.ran = Some("gpu");
                gpu_command(procs, reply);
                return true;
            }
            b"smp" => {
                reply.ran = Some("smp");
                let Some(report) = procs.smp() else {
                    reply.put(b"smp: no processor report\r\n");
                    return true;
                };
                reply.put(b"  CPU STATE   QUEUE BUSY WAIT\r\n");
                for (cpu, core) in report.cores.iter().enumerate().filter(|(_, c)| c.state != CoreState::Absent) {
                    reply.put(b"  ");
                    reply.padded(cpu as u64, 3);
                    reply.put(b" ");
                    reply.put(core.state.name().as_bytes());
                    for _ in core.state.name().len()..8 {
                        reply.put(b" ");
                    }
                    reply.padded(u64::from(core.runnable), 5);
                    reply.padded(u64::from(core.busy), 4);
                    reply.put(b"%");
                    reply.padded(u64::from(core.waiting), 4);
                    reply.put(b"%\r\n");
                }
                reply.put(b"  moves ");
                reply.number(report.moves);
                reply.put(b", recalls ");
                reply.number(report.recalls);
                reply.put(b", tlb rounds ");
                reply.number(report.rounds);
                reply.put(b" (");
                reply.number(report.acks);
                reply.put(b" acks)\r\n  tlb ");
                reply.put(report.tlb.as_bytes());
                if report.warm + report.cold > 0 {
                    reply.put(b" (");
                    reply.number(report.warm);
                    reply.put(b" slices kept entries, ");
                    reply.number(report.cold);
                    reply.put(b" dropped)");
                }
                reply.put(b", fpu ");
                reply.put(report.fpu.as_bytes());
                reply.put(b"\r\n");
                return true;
            }
            [b't', b'a', b's', b'k', b's', b'e', b't', b' ', rest @ ..] => {
                reply.ran = Some("taskset");
                let mut parts = words(rest);
                let pid = parts.next().and_then(|w| core::str::from_utf8(w).ok()).and_then(|t| t.parse::<u64>().ok());
                let mask = parts.next().and_then(parse_mask);
                match (pid, mask, parts.next()) {
                    (Some(pid), Some(mask), None) => match procs.set_affinity(pid, mask) {
                        Ok(()) => {
                            reply.put(b"[");
                            reply.number(pid);
                            reply.put(b"] affinity ");
                            reply.mask(mask);
                            reply.put(b"\r\n");
                        }
                        Err(why) => {
                            reply.put(b"taskset: ");
                            reply.put(why.as_bytes());
                            reply.put(b"\r\n");
                        }
                    },
                    _ => reply.put(b"taskset: give a process id and a CPU mask, like 0x6\r\n"),
                }
                return true;
            }
            [b'n', b'i', b'c', b'e', b' ', rest @ ..] => {
                reply.ran = Some("nice");
                let mut parts = words(rest);
                let pid = parts.next().and_then(|w| core::str::from_utf8(w).ok()).and_then(|t| t.parse::<u64>().ok());
                let priority = parts.next().and_then(Priority::parse);
                match (pid, priority, parts.next()) {
                    (Some(pid), Some(priority), None) => match procs.set_priority(pid, priority) {
                        Ok(()) => {
                            reply.put(b"[");
                            reply.number(pid);
                            reply.put(b"] priority ");
                            reply.put(priority.name().as_bytes());
                            reply.put(b"\r\n");
                        }
                        Err(why) => {
                            reply.put(b"nice: ");
                            reply.put(why.as_bytes());
                            reply.put(b"\r\n");
                        }
                    },
                    _ => reply.put(b"nice: give a process id and low, normal or high\r\n"),
                }
                return true;
            }
            [b'k', b'i', b'l', b'l', b' ', rest @ ..] => {
                reply.ran = Some("kill");
                let pid = core::str::from_utf8(trim(rest)).ok().and_then(|text| text.parse::<u64>().ok());
                match pid.map(|pid| procs.kill(pid)) {
                    Some(Ok(())) => {}
                    Some(Err(why)) => {
                        reply.put(b"kill: ");
                        reply.put(why.as_bytes());
                        reply.put(b"\r\n");
                    }
                    None => reply.put(b"kill: give a process id from ps\r\n"),
                }
                return true;
            }
            _ => {}
        }
        let rest = match line {
            b"run" => None,
            [b'r', b'u', b'n', b' ', rest @ ..] => Some(trim(rest)),
            _ => return false,
        };
        reply.ran = Some("run");
        let Some(mut name) = rest else {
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
            reply.put(b"run NAME starts one in Ring 3; run NAME & in the background;\r\n");
            reply.put(b"install NAME copies it to /apps, where run FILE.elf loads it;\r\n");
            reply.put(b"run FILE starts a program for Linux, Windows or macOS\r\n");
            return true;
        };
        let background = name.ends_with(b"&");
        if background {
            name = trim(&name[..name.len() - 1]);
        }
        // The program, then its arguments, each passed with a NUL after
        // it; quotes keep spaces in one word.
        let mut parts = words(name);
        let name = parts.next().unwrap_or(b"");
        let mut args = [0u8; LINE];
        let mut len = 0;
        for word in parts {
            args[len..len + word.len()].copy_from_slice(word);
            len += word.len() + 1;
        }
        let args = &args[..len];
        // An ELF file on the volume: its name without folder or ".elf".
        let file = name.ends_with(b".elf");
        let known = self.programs.iter().find(|(known, _)| known.as_bytes() == name);
        // Any other file: by what it is, one for Linux, Windows or macOS (ADR-0569).
        let other = if file || known.is_some() { None } else { self.resolve(name) };
        let other = other.filter(|path| volume.kind(path.as_str()).is_some()).and_then(|path| Some((volume.program_for(path.as_str())?, path)));
        let started = if let Some((program, path)) = other {
            // Its own path is its first word.
            let mut all = [0u8; PATH + 2 + LINE];
            let own = path.as_str().as_bytes();
            all[0] = b'/';
            all[1..1 + own.len()].copy_from_slice(own);
            all[own.len() + 2..own.len() + 2 + args.len()].copy_from_slice(args);
            procs.spawn(program, &all[..own.len() + 2 + args.len()]).map(|pid| (pid, ProcName::new(program)))
        } else if file {
            match self.resolve(name) {
                Some(path) => {
                    let stem = path.name().strip_suffix(".elf").unwrap_or(path.name());
                    let stem = if stem.is_empty() { "elf" } else { stem };
                    procs.spawn_file(stem, path.as_str(), volume, args).map(|pid| (pid, ProcName::new(stem)))
                }
                None => Err("path too long"),
            }
        } else if let Some((known, _)) = known {
            procs.spawn(known, args).map(|pid| (pid, ProcName::new(known)))
        } else {
            reply.put(b"no program named ");
            reply.put(printable(name));
            reply.put(b"; run lists them\r\n");
            return true;
        };
        match started {
            Ok((pid, shown)) if background => {
                reply.put(b"[");
                reply.number(pid);
                reply.put(b"] ");
                reply.put(shown.as_str().as_bytes());
                reply.put(b" started\r\n");
            }
            Ok((pid, _)) => {
                self.foreground = Some(pid);
                reply.action = Action::Wait;
            }
            Err(why) => {
                reply.put(b"run: ");
                reply.put(why.as_bytes());
                reply.put(b"\r\n");
            }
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
        self.typed().as_bytes()
    }

    /// Bytes a key produced. `facts` is read only if a command runs. File
    /// commands find no volume; see [`input_on`](Self::input_on).
    #[cfg(test)]
    pub fn input(&mut self, bytes: &[u8], facts: impl FnOnce() -> Facts) -> Reply {
        self.input_on(bytes, facts, &mut NoVolume)
    }

    /// As [`input_with`](Self::input_with), with no processes.
    #[cfg(test)]
    pub fn input_on(&mut self, bytes: &[u8], facts: impl FnOnce() -> Facts, volume: &mut dyn Volume) -> Reply {
        self.input_with(bytes, facts, volume, &mut NoProcesses)
    }

    /// Bytes a key produced, with file commands on `volume` and `run`,
    /// `ps` and `kill` on `procs`. `facts` is read only if a command
    /// runs. While a foreground process runs, only Ctrl-C counts: it
    /// kills that process.
    pub fn input_with(
        &mut self,
        bytes: &[u8],
        facts: impl FnOnce() -> Facts,
        volume: &mut dyn Volume,
        procs: &mut dyn Processes,
    ) -> Reply {
        let mut reply = Reply::new();
        let mut facts = Some(facts);
        if self.parked {
            // As for a program in the foreground.
            if bytes.contains(&0x03) {
                self.parked = false;
                reply.put(b"^C\r\n");
                reply.put(PROMPT);
                self.reset_line();
            }
            return reply;
        }
        if let Some(pid) = self.foreground {
            if bytes.contains(&0x03) {
                reply.put(b"^C\r\n");
                if procs.kill(pid).is_err() {
                    // Already gone: nothing will report it, so stop waiting.
                    self.foreground = None;
                    reply.put(PROMPT);
                }
            }
            return reply;
        }
        for &byte in bytes {
            // Cancellation also recovers from incomplete key sequences and
            // incomplete UTF-8. No partial command may run after cancellation.
            if byte == 0x03 && self.line.selection().is_some() {
                // What is selected is copied, not the line dropped.
                self.copied = self.line.selected().map(Line::of);
                continue;
            }
            if byte == 0x03 {
                self.move_to(self.typed().len(), &mut reply);
                reply.put(b"^C\r\n");
                reply.put(PROMPT);
                self.reset_line();
                continue;
            }
            self.tabbed &= byte == b'\t';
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
                    self.move_to(self.typed().len(), &mut reply);
                    reply.put(b"\r\n");
                    // Neither a truncated nor malformed line is executable.
                    if self.invalid && !self.overflow {
                        reply.ran = Some("unknown");
                        reply.put(b"invalid UTF-8 input\r\n");
                    } else {
                        self.parked = !self.overflow && !self.ready(volume);
                        if self.parked {
                            break;
                        }
                        let read = facts.take().map(|facts| facts());
                        self.run(read.unwrap_or_default(), &mut reply, volume, procs);
                    }
                    self.ran(&mut reply);
                    break;
                }
                0x0c => {
                    reply.put(b"\x1b[2J\x1b[H");
                    self.redraw(&mut reply, false);
                }
                _ if self.overflow || self.invalid => {}
                0x7f | 0x08 => self.line_key(&[byte], &mut reply),
                0x18 => { // Ctrl-X
                    if let Some(selected) = self.line.selected().map(Line::of) {
                        self.copied = Some(selected);
                        self.line_key(&[0x7f], &mut reply);
                    }
                }
                0x01 => self.move_to(0, &mut reply), // Ctrl-A
                0x05 => self.move_to(self.typed().len(), &mut reply), // Ctrl-E
                0x10 => self.recall(true, &mut reply), // Ctrl-P
                0x0e => self.recall(false, &mut reply), // Ctrl-N
                0x0b => { // Ctrl-K: delete to end
                    self.line.move_to(self.line.cursor(), false);
                    self.line.move_to(self.typed().len(), true);
                    self.line.remove();
                    self.redraw(&mut reply, true);
                }
                0x15 => { // Ctrl-U: delete to beginning
                    self.line.move_to(self.line.cursor(), false);
                    self.line.move_to(0, true);
                    self.line.remove();
                    self.redraw(&mut reply, true);
                }
                b'\t' => {
                    let again = core::mem::replace(&mut self.tabbed, true);
                    self.complete(again, &mut reply, volume);
                }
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

    fn ran(&mut self, reply: &mut Reply) {
        if !self.overflow && !self.invalid {
            self.remember();
        }
        self.reset_line();
        if !matches!(reply.action, Action::Halt | Action::Wait) {
            reply.put(PROMPT);
        }
    }

    /// Whether a line that was entered waits for the disk and need not any
    /// more: `go_on` runs it.
    pub fn may_go_on(&self, volume: &mut dyn Volume) -> bool {
        self.parked && self.ready(volume)
    }

    /// Run the line that waited.
    pub fn go_on(&mut self, facts: impl FnOnce() -> Facts, volume: &mut dyn Volume, procs: &mut dyn Processes) -> Reply {
        let mut reply = Reply::new();
        if core::mem::take(&mut self.parked) {
            self.run(facts(), &mut reply, volume, procs);
            self.ran(&mut reply);
        }
        reply
    }

    /// Whether the line reads no file that is still on its way from the disk.
    fn ready(&self, volume: &mut dyn Volume) -> bool {
        let mut copy = [0u8; LINE];
        let line = self.spelled(&mut copy);
        match line {
            b"disk sync" | b"disk eject" => return volume.settled(),
            b"disk check" => return volume.checked(),
            _ => {}
        }
        let mut words = words(line);
        let first = words.next().unwrap_or(b"");
        if first == b"trash" {
            return volume.trash_ready();
        }
        let file = match first {
            b"cat" | b"edit" | b"cp" | b"open" | b"editor" => words.next(),
            b"run" => words.next().filter(|name| name.ends_with(b".elf")),
            b"pkg" => words.next().filter(|&verb| matches!(verb, b"info" | b"install" | b"trust")).and_then(|_| words.next()),
            _ => None,
        };
        let Some(path) = file.and_then(|file| self.resolve(unquote(file).0)) else { return true };
        volume.ready(path.as_str(), first == b"cp")
    }

    /// The line, one spelling for a name however it was typed.
    fn spelled<'c>(&self, copy: &'c mut [u8; LINE]) -> &'c [u8] {
        let line = trim(self.line.as_str().as_bytes());
        let spelled = core::str::from_utf8(line).ok().and_then(|line| unicode_text::nfc(line, copy)).map(str::len);
        let n = spelled.unwrap_or(line.len());
        if spelled.is_none() {
            copy[..n].copy_from_slice(line);
        }
        &copy[..n]
    }

    fn reset_line(&mut self) {
        self.line = Line::EMPTY;
        self.overflow = false;
        self.invalid = false;
        self.pending_len = 0;
        self.pending_need = 0;
        self.escape = Escape::No;
        self.escape_len = 0;
        self.history_pos = 0;
        self.draft = Line::EMPTY;
    }

    fn remember(&mut self) {
        let line = trim(self.typed().as_bytes());
        // Never put shutdown commands into history. Their exact names still
        // work when explicitly typed, but cannot be accidentally recalled.
        if line.is_empty() || matches!(line, b"halt" | b"poweroff" | b"reboot") {
            return;
        }
        if self.history_count != 0 && self.past(1).as_bytes() == line {
            return;
        }
        let mut saved = [0u8; LINE + 1];
        let end = line.len() + 1;
        saved[..end - 1].copy_from_slice(line);
        self.history.copy_within(..HISTORY_BYTES - end, end);
        self.history[..end].copy_from_slice(&saved[..end]);
        // What went over the end is no longer whole.
        let whole = self.history.iter().filter(|&&byte| byte == 0).count();
        self.history_count = (self.history_count + 1).min(HISTORY).min(whole);
    }

    /// Entry `n` of the history, 1 the newest.
    fn past(&self, n: usize) -> &str {
        let entry = self.history.split(|&byte| byte == 0).nth(n - 1).unwrap_or(b"");
        core::str::from_utf8(entry).unwrap_or("")
    }

    fn recall(&mut self, older: bool, reply: &mut Reply) {
        if older {
            if self.history_pos == self.history_count {
                return;
            }
            if self.history_pos == 0 {
                self.draft = self.line;
            }
            self.history_pos += 1;
        } else {
            if self.history_pos == 0 {
                return;
            }
            self.history_pos -= 1;
        }
        self.line = if self.history_pos == 0 {
            self.draft
        } else {
            Line::of(self.past(self.history_pos))
        };
        self.redraw(reply, true);
    }

    fn edit_key(&mut self, final_byte: u8, reply: &mut Reply) {
        if self.overflow || self.invalid || self.escape_len > self.escape_params.len() {
            return;
        }
        match (&self.escape_params[..self.escape_len], final_byte) {
            (b"", b'A') => self.recall(true, reply),
            (b"", b'B') => self.recall(false, reply),
            (params, _) => {
                let mut key = [0x1b, b'[', 0, 0, 0, 0, 0, 0];
                key[2..2 + params.len()].copy_from_slice(params);
                key[2 + params.len()] = final_byte;
                self.line_key(&key[..3 + self.escape_len], reply);
            }
        }
    }

    /// Give the line a key, and show what that did.
    fn line_key(&mut self, bytes: &[u8], reply: &mut Reply) {
        let before = self.line;
        let did = self.line.key("wolf:~$ ", bytes);
        let (was, now) = (before.as_str(), self.typed());
        let alone = before.selection().is_none() && self.line.selection().is_none();
        let at_end = before.cursor() == was.len() && self.line.cursor() == now.len();
        match did {
            Did::Nothing => {}
            Did::Full => self.overflow = true,
            Did::Moved if alone => {
                let (from, to) = (self.cells_to(before.cursor()), self.cells_to(self.line.cursor()));
                Self::shift_cursor(reply, from.abs_diff(to), if to < from { b"D" } else { b"C" });
            }
            Did::Changed if alone && at_end && now.starts_with(was) => reply.put(&now.as_bytes()[was.len()..]),
            Did::Changed if alone && at_end && was.starts_with(now)
                && unicode_text::text_width(was) == unicode_text::text_width(now) + 1 => reply.put(b"\x08 \x08"),
            Did::Moved | Did::Changed => self.redraw(reply, true),
        }
    }

    /// What was copied from the line since this was asked last.
    pub fn take_copied(&mut self) -> Option<Line<LINE>> {
        self.copied.take()
    }

    /// The line's text. Every editing position is between characters.
    fn typed(&self) -> &str {
        self.line.as_str()
    }

    /// Cells before position `at`, as WolfTerminal counts them (ADR-0449).
    fn cells_to(&self, at: usize) -> usize {
        self.typed().get(..at).map_or(0, unicode_text::text_width)
    }

    fn shift_cursor(reply: &mut Reply, count: usize, direction: &[u8]) {
        if count != 0 {
            reply.put(b"\x1b[");
            reply.number(count as u64);
            reply.put(direction);
        }
    }

    fn move_to(&mut self, pos: usize, reply: &mut Reply) {
        let (selected, from) = (self.line.selection().is_some(), self.cells_to(self.line.cursor()));
        self.line.move_to(pos, false);
        let to = self.cells_to(pos);
        if selected {
            self.redraw(reply, false);
        } else {
            Self::shift_cursor(reply, from.abs_diff(to), if to < from { b"D" } else { b"C" });
        }
    }

    fn redraw(&self, reply: &mut Reply, erase_tail: bool) {
        reply.put(b"\r");
        reply.put(PROMPT);
        let line = self.typed();
        if let Some((from, to)) = self.line.selection() {
            reply.put(&line.as_bytes()[..from]);
            reply.put(b"\x1b[7m");
            reply.put(&line.as_bytes()[from..to]);
            reply.put(b"\x1b[m");
            reply.put(&line.as_bytes()[to..]);
        } else {
            reply.put(line.as_bytes());
        }
        if erase_tail {
            reply.put(b"\x1b[K");
        }
        Self::shift_cursor(reply, self.cells_to(line.len()) - self.cells_to(self.line.cursor()), b"D");
    }

    fn insert(&mut self, bytes: &[u8], reply: &mut Reply) {
        if !self.overflow && !self.invalid {
            self.line_key(bytes, reply);
        }
    }

    fn complete(&mut self, again: bool, reply: &mut Reply, volume: &mut dyn Volume) {
        let len = self.typed().len();
        if self.line.cursor() != len || len == 0 {
            return;
        }
        // Only unique matches extend the line. Tab never runs a command.
        let mut matches = COMPLETIONS.iter().copied()
            .filter(|candidate| candidate.starts_with(self.typed().as_bytes()));
        let Some(candidate) = matches.next() else { return self.complete_name(again, reply, volume) };
        if matches.next().is_none() {
            // A whole command may take a name.
            if candidate.len() == len {
                return self.complete_name(again, reply, volume);
            }
            self.insert(&candidate[len..], reply);
        } else if again {
            reply.put(b"\r\n");
            let typed = self.line;
            for candidate in COMPLETIONS.iter().filter(|candidate| candidate.starts_with(typed.as_str().as_bytes())) {
                reply.put(trim(candidate));
                reply.put(b"  ");
            }
            self.again(reply);
        }
    }

    /// The prompt and the line once more, below what was shown.
    fn again(&mut self, reply: &mut Reply) {
        reply.put(b"\r\n");
        reply.put(PROMPT);
        reply.put(self.typed().as_bytes());
    }

    /// Tab in the last word of a command that takes names: what all names
    /// that begin so have in common, and a second time the names.
    fn complete_name(&mut self, again: bool, reply: &mut Reply, volume: &mut dyn Volume) {
        let line = self.line;
        let typed = line.as_str();
        let Some((before, word)) = typed.rsplit_once(' ') else { return };
        let command = before.split(' ').next().unwrap_or("");
        if !NAMING.contains(&command.as_bytes()) || word.contains('"') {
            return;
        }
        let (folder, start) = word.rfind('/').map_or(("", word), |at| (&word[..at + 1], &word[at + 1..]));
        let Some(folder) = self.resolve(folder.as_bytes()) else { return };
        let mut common = Line::<LINE>::EMPTY;
        let (mut found, mut ends) = (0usize, false);
        let listed = volume.list(folder.as_str(), &mut |name, is_folder, _| {
            // A name with spaces has to be quoted from its beginning on.
            if !name.starts_with(start) || name.contains(' ') || name.len() > LINE {
                return;
            }
            found += 1;
            ends = is_folder;
            if found == 1 {
                common = Line::of(name);
            } else {
                let same: usize = common.as_str().chars().zip(name.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
                common = Line::of(&name[..same]);
            }
        });
        if listed.is_err() || found == 0 {
            return;
        }
        let rest = &common.as_str().as_bytes()[start.len()..];
        if !rest.is_empty() || found == 1 {
            self.insert(rest, reply);
            if found == 1 && ends && !self.overflow {
                self.insert(b"/", reply);
            }
        } else if again {
            reply.put(b"\r\n");
            let mut shown = 0;
            let _ = volume.list(folder.as_str(), &mut |name, is_folder, _| {
                if name.starts_with(start) && !name.contains(' ') {
                    shown += 1;
                    if shown <= CHOICES {
                        reply.put(name.as_bytes());
                        reply.put(if is_folder { b"/  " } else { b"  " });
                    }
                }
            });
            if shown > CHOICES {
                reply.put(b"...");
            }
            self.again(reply);
        }
    }

    /// A command that opens an application, if `line` is one: say so and
    /// say true. `open NAME` takes an application, a folder or a file.
    fn app_command(&mut self, line: &[u8], reply: &mut Reply, volume: &mut dyn Volume) -> bool {
        let mut words = words(line);
        let Some(word) = words.next() else { return false };
        let (argument, more) = (words.next().map(|word| unquote(word).0), words.next().is_some());
        let opens = word == b"open";
        let Some(app) = (if opens { argument.and_then(App::find) } else { App::find(word) }) else {
            if !opens {
                return false;
            }
            reply.ran = Some("open");
            if argument.is_none() || more {
                reply.put(b"open settings | files | monitor | editor | terminal\r\nopen FOLDER shows it in WolfFiles, open FILE in the program for it\r\n");
                return true;
            }
            return self.open_path(argument.unwrap_or(b""), None, reply, volume);
        };
        reply.ran = Some("open");
        let path = if opens { None } else { argument };
        match (app, path) {
            _ if more => reply.put(b"takes one name\r\n"),
            (App::Files | App::Editor, Some(path)) => return self.open_path(path, Some(app), reply, volume),
            (_, Some(_)) => reply.put(b"takes no name\r\n"),
            _ => {
                self.edit = self.cwd;
                reply.action = Action::Open(app);
            }
        }
        true
    }

    /// Open the folder or file `name` in `app`, or in what fits it.
    fn open_path(&mut self, name: &[u8], app: Option<App>, reply: &mut Reply, volume: &mut dyn Volume) -> bool {
        reply.ran = Some("open");
        let refused = |reply: &mut Reply, why: &[u8]| {
            reply.put(b"open: ");
            reply.put(why);
            reply.put(b"\r\n");
        };
        let Some(path) = self.resolve(name) else {
            refused(reply, b"path too long");
            return true;
        };
        let kind = if path.len == 0 { Some(true) } else { volume.kind(path.as_str()) };
        self.edit = path;
        match (kind, app) {
            (Some(true), None) if let Some(program) = volume.program_for(path.as_str()) => reply.action = Action::Show(program),
            (Some(true), None | Some(App::Files)) => reply.action = Action::Open(App::Files),
            (Some(true), _) => refused(reply, b"is_a_folder"),
            (Some(false), Some(App::Files)) => refused(reply, b"not_a_folder"),
            (None, Some(App::Editor)) if volume.writable(path.as_str()) => reply.action = Action::Edit,
            (None, _) => refused(reply, b"not_found"),
            (Some(false), None) if let Some(program) = volume.program_for(path.as_str()) => reply.action = Action::Show(program),
            (Some(false), _) if !volume.writable(path.as_str()) => refused(reply, b"read_only; cat shows it"),
            (Some(false), _) => reply.action = Action::Edit,
        }
        true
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
            b"pwd" | b"ls" | b"cd" | b"cat" | b"mkdir" | b"touch" | b"rm" | b"mv" | b"cp" | b"edit" | b"echo" | b"trash" => word,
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
            b"trash" => "trash",
            _ => "echo",
        });
        let mut args = words(rest);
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
                        let (text, target) = (&rest[..at], unquote(trim(&rest[at + 3..])).0);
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
            b"trash" => {
                let done = match (first, second) {
                    _ if more => Err(b"takes one name".as_slice()),
                    (None, _) => {
                        let mut shown = 0;
                        volume.trashed(&mut |name, origin| {
                            shown += 1;
                            for part in ["  ", name, origin.map_or("", |_| "  from /"), origin.unwrap_or(""), "\r\n"] {
                                reply.put(part.as_bytes());
                            }
                        });
                        if shown == 0 {
                            reply.put(b"  (empty)\r\n");
                        }
                        Ok(())
                    }
                    (Some(b"empty"), None) => volume.empty_trash(),
                    (Some(b"back"), Some(name)) => core::str::from_utf8(name).map_err(|_| b"not_found".as_slice()).and_then(|name| volume.put_back(name)),
                    (Some(_), Some(_)) => Err(b"takes one name".as_slice()),
                    (name, None) => match path(self, name) {
                        Some(p) if p.len == 0 => Err(b"not the root".as_slice()),
                        Some(p) => volume.trash(p.as_str()),
                        None => Err(b"path too long".as_slice()),
                    },
                };
                if let Err(why) = done {
                    refused(reply, why);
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
                    // A name with spaces is shown as it is typed: quoted.
                    let quote = entry.contains(' ');
                    if quote {
                        reply.put(b"\"");
                    }
                    reply.put(entry.as_bytes());
                    if quote {
                        reply.put(b"\"");
                    }
                    if folder {
                        reply.put(b"/  folder");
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
                    b"edit" if !volume.writable(p.as_str()) => Err(b"read_only".as_slice()),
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

    fn run(&mut self, facts: Facts, reply: &mut Reply, volume: &mut dyn Volume, procs: &mut dyn Processes) {
        if !self.overflow {
            let mut copy = [0u8; LINE];
            let n = self.spelled(&mut copy).len();
            if self.app_command(&copy[..n], reply, volume)
                || self.file_command(&copy[..n], reply, volume)
                || self.process_command(&copy[..n], reply, procs, volume)
            {
                return;
            }
            if let Some(rest) = copy[..n].strip_prefix(b"screenshot")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                reply.ran = Some("screenshot");
                match Shot::asked(rest, SCREENS) {
                    Some(shot) => reply.action = Action::Screenshot(shot),
                    None => reply.put(b"usage: screenshot [all|window|screen|1|2] [png|bmp]\r\n"),
                }
                return;
            }
            if let [b's', b'c', b'a', b'l', b'e', rest @ ..] = &copy[..n]
                && (rest.is_empty() || rest[0] == b' ')
            {
                return scale_command(trim(rest), facts, reply);
            }
            if let [b'd', b'a', b't', b'e', rest @ ..] = &copy[..n]
                && (rest.is_empty() || rest[0] == b' ')
            {
                return date_command(trim(rest), facts, reply);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"screens")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                return screens_command(trim(rest), facts, reply);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"device")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                return device_command(trim(rest), facts, reply);
            }
            if &copy[..n] == b"sleep" {
                reply.ran = Some("sleep");
                return match facts.no_sleep {
                    None => {
                        reply.action = Action::Sleep;
                        reply.put(b"sleeping: a key or the power button wakes the machine\r\n");
                    }
                    Some(why) => reply.line(format_args!("this machine does not sleep: {}", Spaced(why))),
                };
            }
            if &copy[..n] == b"hibernate" {
                reply.ran = Some("hibernate");
                return match facts.no_sleep {
                    None if facts.setup.vault.is_none() && !facts.setup.exposed => reply.put(b"not hibernated: whoever has the disk could read what is open.\r\n`vault set` chooses a passphrase that prevents it;\r\n`power hibernate unprotected` allows it all the same\r\n"),
                    None => {
                        reply.action = Action::Hibernate;
                        reply.put(b"saving the session: the next start goes on with it\r\n");
                    }
                    Some(why) => reply.line(format_args!("this machine does not hibernate: {}", Spaced(why))),
                };
            }
            if &copy[..n] == b"lock" {
                reply.ran = Some("lock");
                reply.action = Action::Lock;
                if facts.setup.vault.is_none() {
                    reply.action = Action::None;
                    reply.put(b"no passphrase to lock with: `vault set` chooses one\r\n");
                }
                return;
            }
            if let Some(rest) = copy[..n].strip_prefix(b"vault")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                let mut count = 0;
                volume.people(&mut |_, _| count += 1);
                if trim(rest) == b"remove" && count > 1 {
                    reply.ran = Some("vault");
                    return reply.put(b"it stays: this machine is not yours alone, see `people`\r\n");
                }
                return vault_command(trim(rest), facts, reply, volume);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"people")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                return people_command(trim(rest), facts, reply, volume);
            }
            if &copy[..n] == b"hw" {
                reply.ran = Some("hw");
                return hardware(&facts, reply);
            }
            if &copy[..n] == b"signout" {
                reply.ran = Some("signout");
                reply.action = Action::SignOut;
                return;
            }
            if &copy[..n] == b"energy" {
                return energy_command(procs, reply);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"language")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                return language_command(trim(rest), facts, reply);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"brightness")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                return brightness_command(trim(rest), facts, reply);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"power")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                power_command(trim(rest), facts, &procs.sensors(), reply);
                if rest.is_empty() {
                    procs.speeds(&mut |text| reply.line(text));
                }
                return;
            }
            if let Some(rest) = copy[..n].strip_prefix(b"access")
                && rest.first().is_none_or(|&b| b == b' ')
            {
                return access_command(trim(rest), facts, reply);
            }
            if let Some(rest) = copy[..n].strip_prefix(b"resolution")
                && (rest.is_empty() || rest[0] == b' ')
            {
                return resolution_command(trim(rest), facts, reply);
            }
        }
        let line = trim(self.line.as_str().as_bytes());
        match line {
            b"font" if !self.overflow => {
                reply.ran = Some("font");
                reply.put(concat!(
                    "ΩЖяπ€ → ✓\r\n",
                    "Greek: Ελληνικά\r\n",
                    "Cyrillic: Привет, Україна\r\n",
                    "Latin: İstanbul, français, Español\r\n",
                    "Han, kana, Hangul: 漢字 かな カナ 한국어\r\n",
                    "Arabic: السلام عليكم\r\n",
                    "Hebrew: שָׁלוֹם עולם\r\n",
                    "Devanagari: नमस्ते हिन्दी\r\n",
                    "Thai: สวัสดี\r\n",
                    "No glyph: \u{13000}\r\n",
                ).as_bytes());
                return;
            }
            _ if !self.overflow && line.starts_with(b"layout ") => {
                // `tr` is short for the layout most Turkish keyboards have.
                let code = match &line[7..] {
                    b"tr" => b"tr-q",
                    code => code,
                };
                if let Some(layout) = KeyLayout::find(code) {
                    reply.ran = Some(match layout {
                        KeyLayout::TurkishQ => "layout_tr",
                        KeyLayout::Us => "layout_us",
                        KeyLayout::German => "layout_de",
                        KeyLayout::Sheet(_) => "layout_other",
                    });
                    reply.action = Action::Layout(layout);
                    reply.put(b"keyboard layout: ");
                    reply.put(layout.name().as_bytes());
                    reply.put(b"\r\n");
                    return;
                }
            }
            b"layouts" if !self.overflow => {
                reply.ran = Some("layouts");
                reply.put(b"layout CODE chooses one; Left GUI+Space goes back to the last:\r\n");
                for place in 0..KeyLayout::COUNT {
                    let code = KeyLayout::at(place).code().as_bytes();
                    reply.put(code);
                    reply.put(if place % 13 == 12 { b"\r\n" } else { b" " });
                }
                reply.put(b"\r\n");
                return;
            }
            _ => {}
        }
        let command = if self.overflow { Command::TooLong } else { Command::parse(line) };
        reply.ran = Some(name(command));
        match command {
            Command::Empty => {}
            Command::Help => reply.put(
                b"commands:\r\n  help about cpu gpu pci device devices bluetooth sensors power mem status\r\n  layouts, layout tr|us|de|..., scale auto|100-400, font, clear\r\n  resolution [2] [WxH|off], screens, access, date [zone +HH:MM]\r\n  screenshot [all|window|screen|1|2] [png|bmp], or Print Screen\r\n  files: pwd ls cd cat mkdir touch rm mv cp edit echo trash\r\n  programs: run [NAME|FILE.elf [ARG...] [&]], ps,\r\n    kill PID, nice PID low|normal|high, install NAME\r\n  packages: pkg list|info|install FILE|remove\r\n  cpus: smp, taskset PID MASK\r\n  audio: mic|camera allow|deny PID, sound [PID 0-100|mute|unmute]\r\n  network: net, net allow|deny PID, net serve PID [all]\r\n  storage: disk, disk check|sync|eject|format|\r\n    install|update|rollback|trust\r\n  energy brightness lock vault people signout sleep hibernate halt\r\n  poweroff reboot language\r\n  open: settings, files [FOLDER], monitor, editor [FILE], open APP|PATH\r\n  keys (docs/keys.txt): Tab completes, Up/Down recall,\r\n    Ctrl-C cancels, Ctrl-L clears\r\n",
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
            Command::Clear => reply.put(b"\x1b[2J\x1b[H\x1b[3J"),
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
            Command::TooLong => reply.line(format_args!("line too long: at most {LINE} bytes")),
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

/// A CPU mask: decimal, or hexadecimal after `0x`.
fn parse_mask(word: &[u8]) -> Option<u64> {
    let text = core::str::from_utf8(word).ok()?;
    match text.strip_prefix("0x") {
        Some(hex) if !hex.is_empty() => u64::from_str_radix(hex, 16).ok(),
        Some(_) => None,
        None => text.parse().ok(),
    }
}

/// The words of a command's arguments: split at spaces, except inside a
/// pair of double quotes, which keep a name with spaces in one word and are
/// not part of it (`cp "my notes.txt" docs`). A quote left open runs to the
/// end of the line. Empty words, `""` included, are skipped.
fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = line;
    core::iter::from_fn(move || loop {
        rest = trim(rest);
        let (word, after) = match rest {
            [] => return None,
            [b'"', inner @ ..] => match inner.iter().position(|&b| b == b'"') {
                Some(end) => (&inner[..end], &inner[end + 1..]),
                None => (inner, &inner[inner.len()..]),
            },
            _ => match rest.iter().position(|&b| b == b' ') {
                Some(end) => (&rest[..end], &rest[end..]),
                None => (rest, &rest[rest.len()..]),
            },
        };
        rest = after;
        if !word.is_empty() {
            return Some(word);
        }
    })
}

/// `word` without the double quotes around it, if it has a pair.
fn unquote(word: &[u8]) -> (&[u8], bool) {
    match word {
        [b'"', inner @ .., b'"'] => (inner, true),
        _ => (word, false),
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
/// The exception a CPL3 fault raised, for `ended`.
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
    use wolfos_model::screenshot::What;

    fn facts() -> Facts {
        Facts {
            tpm: false,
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
            setup: Setup::PLAIN,
            sound: false,
            screens: Default::default(),
            unix: Some(1_798_398_309),
            zone: 180,
            power_plan: true,
            no_sleep: None,
            panel: None,
            device: Seen::default(),
            machine: Machine::default(),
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
    fn sleep_is_an_action_or_says_why_not() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"sleep\r");
        assert_eq!((reply.ran, reply.action), (Some("sleep"), Action::Sleep));
        let reply = typed(&mut shell, b"hibernate\r");
        assert_eq!((reply.ran, reply.action), (Some("hibernate"), Action::None), "not without being allowed to");
        assert!(text(&reply).contains("whoever has the disk"));
        typed(&mut shell, b"hibernate");
        let allowed = shell.input(b"\r", || Facts { setup: Setup { exposed: true, ..Setup::PLAIN }, ..facts() });
        assert_eq!((allowed.ran, allowed.action), (Some("hibernate"), Action::Hibernate));
        typed(&mut shell, b"sleep now");
        assert_eq!(shell.input(b"\r", facts).action, Action::None);
        typed(&mut shell, b"sleep");
        let refused = shell.input(b"\r", || Facts { no_sleep: Some("untried_hardware"), ..facts() });
        assert_eq!(refused.action, Action::None);
        assert!(text(&refused).contains("does not sleep: untried hardware"));
    }

    #[test]
    fn a_passphrase_is_asked_for_where_nobody_else_reads_it() {
        use wolfos_model::{argon2id::Cost, vault::Record};
        let set = Setup { vault: Some(Record { cost: Cost { blocks: 19 << 10, passes: 3 }, salt: [1; 16], public: [2; 32], chip: false, spare: false }), ..Setup::PLAIN };
        let mut shell = Shell::new();
        let mut run = |line: &str, setup| {
            typed(&mut shell, line.as_bytes());
            let reply = shell.input(b"\r", || Facts { setup, ..facts() });
            (reply.action, text(&reply).to_string())
        };
        assert_eq!(run("lock", Setup::PLAIN).0, Action::None);
        assert_eq!(run("lock", set).0, Action::Lock);
        assert_eq!(run("vault set", Setup::PLAIN).0, Action::Ask(Purpose::Set(Part::Nowhere)));
        assert_eq!(run("vault set tpm", Setup::PLAIN).0, Action::None);
        assert!(run("vault set start", Setup::PLAIN).1.contains("no TPM WolfOS can use"));
        assert_eq!(run("vault set", set).0, Action::Ask(Purpose::Replace(Part::Nowhere)));
        // How the machine started must be known for that one.
        for (measured, setup, action, told) in [
            (false, Setup::PLAIN, Action::None, "vault set start: it started through a BIOS"),
            (true, Setup::PLAIN, Action::Ask(Purpose::Set(Part::TpmForThisStart)), ""),
            (true, set, Action::Ask(Purpose::Replace(Part::TpmForThisStart)), ""),
        ] {
            let (mut reply, mut mem) = (Reply::new(), Mem::seeded());
            if !measured {
                mem.write("not-measured", b"").unwrap();
            }
            vault_command(b"set start", Facts { setup, tpm: true, ..facts() }, &mut reply, &mut mem);
            assert!(reply.action == action && text(&reply).contains(told));
        }
        assert_eq!(run("vault remove", set).0, Action::Ask(Purpose::Remove));
        assert_eq!(run("vault remove", Setup::PLAIN).0, Action::None);
        assert_eq!((run("vault recovery", set).0, run("vault recovery", Setup::PLAIN).0), (Action::Ask(Purpose::Spare), Action::None));
        assert_eq!(run("vault lock manual", set).0, Action::Setup(Setup { patient: true, ..set }));
        assert_eq!(run("vault lock auto", Setup { patient: true, ..set }).0, Action::Setup(set));
        // One typed behind the command is not taken: it would stay on the screen.
        assert!(run("vault set secret", Setup::PLAIN).1.contains("vault set [tpm | start] | recovery | remove"));
        assert!(run("vault", Setup::PLAIN).1.contains("no passphrase"));
        assert!(run("vault", set).1.contains("19 MiB, 3 times over"));
        assert_eq!(run("hibernate", set).0, Action::Hibernate);
        assert!(run("power", set).1.contains("only the passphrase opens it"));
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
        assert!(text(&reply).contains("한국어"));
        assert!(text(&reply).contains("No glyph: \u{13000}"));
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
        let reply = typed(&mut shell, b"layout gr\r");
        assert_eq!((reply.ran, reply.action), (Some("layout_other"), Action::Layout(KeyLayout::find(b"gr").unwrap())));
        // The list has every one, and fits in an answer.
        let reply = typed(&mut shell, b"layouts\r");
        let list = text(&reply);
        assert!((0..KeyLayout::COUNT).all(|place| list.split_whitespace().any(|code| code == KeyLayout::at(place).code())), "{list}");
        for line in [b"layout\r".as_slice(), b"layout xx\r", b"layout \r", b"Layout us\r"] {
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
        assert_eq!(shell.line.cursor(), 3);
        shell.input(b"\x1b[3~", facts);
        assert_eq!(shell.line(), "aşz".as_bytes());
        assert_eq!(shell.line.cursor(), 3);
        let reply = shell.input(b"x", facts);
        assert!(reply.as_bytes().ends_with("aşxz\x1b[K\x1b[1D".as_bytes()));
        shell.input(b"\x7f", facts);
        shell.input(b"\x7f", facts);
        assert_eq!(shell.line(), b"az");
        assert_eq!(shell.line.cursor(), 1);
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
        assert_eq!(shell.line.cursor(), 3);
        assert!(shell.input(b"\x1b[C\x1b[3~", facts).as_bytes().is_empty());
        shell.input(b"\x01\x1b[C\x0b", facts);
        assert_eq!(shell.line(), b"c");
        shell.input(b"abc", facts);
        shell.input(b"\x1b[D\x1b[D\x15", facts);
        assert_eq!(shell.line(), b"bc");
        assert_eq!(shell.line.cursor(), 0);
        shell.input(b"\x1bOF", facts);
        assert_eq!(shell.line.cursor(), 2);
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
        assert_eq!(shell.line.cursor(), 2);
    }

    #[test]
    fn a_part_of_the_line_is_selected_copied_and_replaced() {
        let mut shell = Shell::new();
        shell.input("echo ölçüm x".as_bytes(), facts);
        shell.input(b"\x1b[1;5D\x1b[1;5D", facts);
        let reply = shell.input(b"\x1b[1;2C\x1b[1;2C", facts);
        assert!(text(&reply).ends_with("echo \x1b[7möl\x1b[mçüm x\x1b[K\x1b[5D"), "{:?}", text(&reply));
        // Ctrl-C copies what is selected and keeps the line.
        assert_eq!(shell.input(b"\x03", facts).as_bytes(), b"");
        assert_eq!(shell.take_copied().unwrap().as_str(), "öl");
        assert!(shell.take_copied().is_none());
        shell.input(b"\x18", facts);
        assert_eq!(shell.take_copied().unwrap().as_str(), "öl");
        assert_eq!(shell.line(), "echo çüm x".as_bytes());
        // Text typed takes the selection's place, Enter runs the line as it is.
        shell.input(b"\x1b[1;6C", facts);
        shell.input(b"hi", facts);
        assert_eq!(shell.line(), b"echo hi x");
        shell.input(b"\x1b[1;6D", facts);
        assert_eq!(shell.input(b"\r", facts).ran, Some("echo"));
        // Without a selection Ctrl-C still drops the line.
        shell.input(b"abc", facts);
        assert!(text(&shell.input(b"\x03", facts)).contains("^C"));
        assert_eq!(shell.line(), b"");
    }

    #[test]
    fn arrows_follow_text_from_the_right() {
        let mut shell = Shell::new();
        shell.input("cat שלום".as_bytes(), facts);
        // The end is right of the word; the arrow goes to its first letter,
        // which stands there, and on to its last.
        shell.input(b"\x1b[D", facts);
        assert_eq!(shell.line.cursor(), 4);
        shell.input(b"\x1b[D", facts);
        assert_eq!(shell.line.cursor(), 6);
        shell.input(b"\x1b[C\x1b[C", facts);
        assert_eq!(shell.line.cursor(), 12);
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
        assert_eq!(shell.line.cursor(), 2);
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
    fn long_lines_push_older_ones_out_of_the_history_whole() {
        let mut shell = Shell::new();
        let line = |n: usize| format!("{n}{}", "x".repeat(LINE - 2));
        for n in 0..6 {
            shell.input((line(n) + "\r").as_bytes(), facts);
        }
        assert_eq!(shell.history_count, 4);
        for n in (2..6).rev() {
            shell.input(b"\x1b[A", facts);
            assert_eq!(shell.line(), line(n).as_bytes());
        }
        assert!(shell.input(b"\x1b[A", facts).as_bytes().is_empty());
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
        let before = shell.history;
        shell.input(b"  reboot \r", facts);
        shell.input(b"halt\r", facts);
        shell.input(b"poweroff\r", facts);
        shell.input(b"  \r", facts);
        assert_eq!(shell.history, before);
        shell.input(b"\x1b[A", facts);
        assert_eq!(shell.line(), format!("cmd{}", HISTORY + 2).as_bytes());
    }

    #[test]
    fn tab_completes_only_a_unique_prefix_and_never_executes() {
        let mut shell = Shell::new();
        shell.input(b"p", facts);
        assert_eq!(shell.input(b"\t", facts).as_bytes(), b"");
        // `power` is a command, and `poweroff` another.
        shell.input(b"owe\t", facts);
        assert_eq!(shell.line(), b"powe");
        shell.input(b"ro", facts);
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
    fn applications_folders_and_files_open_from_the_prompt() {
        let (mut shell, mut mem) = (Shell::new(), Mem::seeded());
        let mut opens = |line: &str| {
            let (text, ran, action) = run_on(&mut shell, &mut mem, line);
            (text, ran, action, shell.edit_path().to_string())
        };
        for (line, app) in [
            ("settings", App::Settings), ("wolfsettings", App::Settings), ("WolfSettings", App::Settings), ("open settings", App::Settings),
            ("monitor", App::Monitor), ("open WolfMonitor", App::Monitor), ("editor", App::Editor), ("open editor", App::Editor),
            ("open terminal", App::Terminal), ("files", App::Files), ("wolffiles", App::Files),
        ] {
            let (text, ran, action, _) = opens(line);
            assert_eq!((text.as_str(), ran, action), ("", Some("open"), Action::Open(app)), "{line}");
        }
        // A folder in WolfFiles, a file in what is made for it.
        assert_eq!((opens("files docs").2, opens("files docs").3.as_str()), (Action::Open(App::Files), "docs"));
        assert_eq!((opens("open docs").2, opens("open /").3.as_str()), (Action::Open(App::Files), ""));
        let (_, _, action, path) = opens("open docs/readme.txt");
        assert_eq!((action, path.as_str()), (Action::Edit, "docs/readme.txt"));
        opens("mkdir notes");
        opens("touch notes/a.png");
        let (_, _, action, path) = opens("open notes/a.png");
        assert_eq!((action, path.as_str()), (Action::Show("view"), "notes/a.png"));
        assert_eq!(opens("editor notes/a.png").2, Action::Edit, "asked for by name");
        assert_eq!(opens("editor new.txt").2, Action::Edit);
        // What cannot be opened says why and does nothing.
        for (line, why) in [
            ("open nowhere", "open: not_found"), ("files docs/readme.txt", "open: not_a_folder"), ("editor docs", "open: is_a_folder"),
            ("settings now", "takes no name"), ("files a b", "takes one name"), ("open", "open settings | files"), ("open a b", "open settings | files"),
        ] {
            let (text, ran, action, _) = opens(line);
            assert!(text.contains(why), "{line}: {text}");
            assert_eq!((ran, action), (Some("open"), Action::None), "{line}");
        }
        assert_eq!(opens("settingsx").1, Some("unknown"));
        assert!(opens("help").0.contains("open: settings, files [FOLDER], monitor, editor [FILE]"));
    }

    #[test]
    fn tab_completes_names_and_twice_shows_the_choices() {
        let (mut shell, mut mem) = (Shell::new(), Mem::seeded());
        for line in ["mkdir notes", "touch notes/alpha.txt", "touch notes/alps.txt", "touch notes/ışık.txt", "touch notes/ışın.txt", "touch \"notes/a b.txt\""] {
            run_on(&mut shell, &mut mem, line);
        }
        let mut tab = |typed: &str| {
            let reply = shell.input_on(format!("\x03{typed}").as_bytes(), facts, &mut mem);
            let shown = text(&reply).to_string();
            (std::str::from_utf8(shell.line()).unwrap().to_string(), shown)
        };
        assert_eq!(tab("cat do\t").0, "cat docs/");
        assert_eq!(tab("cat docs/r\t").0, "cat docs/readme.txt");
        assert_eq!(tab("open no\t").0, "open notes/");
        assert_eq!(tab("mv docs/readme.txt no\t").0, "mv docs/readme.txt notes/");
        // As far as all agree, never through half a letter.
        assert_eq!(tab("cat notes/al\t").0, "cat notes/alp");
        assert_eq!(tab("cat notes/ı\t").0, "cat notes/ışı");
        // The second Tab shows what there is, and the line again.
        let (line, shown) = tab("cat notes/alp\t\t");
        assert_eq!(line, "cat notes/alp");
        assert!(shown.contains("alpha.txt  alps.txt  ") && shown.ends_with("cat notes/alp"), "{shown}");
        assert!(!tab("cat notes/alp\t").1.contains("alpha"), "one Tab shows nothing");
        // Commands too, without running any.
        let (line, shown) = tab("p\t\t");
        assert!(line == "p" && shown.contains("poweroff  ") && shown.contains("pwd  "), "{shown}");
        // Nothing to complete, or not a name's place.
        for line in ["cat nowhere/x\t", "cat zz\t\t", "echo do\t", "cat \"no\t"] {
            assert_eq!(tab(line).0, line.trim_end_matches('\t'));
        }
        assert_eq!(tab("sett\t").0, "settings");
    }

    #[test]
    fn the_kind_of_machine_is_told_and_chosen() {
        use wolfos_model::device_profile::{Acpi, Decision, Smbios, Source};
        let mut shell = Shell::new();
        let device = Seen {
            decision: Decision { profile: Profile::Laptop, source: Source::Chassis },
            smbios: Smbios { chassis: 10, maker: Some("Wolf Works"), product: Some("Howl 14"), ..Smbios::default() },
            acpi: Acpi { power_profile: 2, battery: Some(true), lid: None },
        };
        let mut ask = |line: &[u8], setup| {
            let reply = shell.input(line, || Facts { device, setup, ..facts() });
            (reply.action, text(&reply).to_string())
        };
        let (action, shown) = ask(b"device\r", Setup::PLAIN);
        assert!(action == Action::None && shown.contains("device: Laptop, found: the SMBIOS chassis type\r\nmaker: Wolf Works\r\nmodel: Howl 14\r\nbattery: yes, lid: not known\r\n"), "{shown}");
        let tablet = Setup { device: Some(Profile::Tablet), ..Setup::PLAIN };
        let (action, shown) = ask(b" device tablet \r", Setup::PLAIN);
        assert!(action == Action::Setup(tablet) && shown.contains("device: Tablet, chosen\r\nfound: Laptop, the SMBIOS chassis type\r\n"), "{shown}");
        assert_eq!(ask(b"device auto\r", tablet).0, Action::Setup(Setup::PLAIN));
        let (action, shown) = ask(b"device toaster\r", tablet);
        assert!(action == Action::None && shown.contains("device auto | desktop | laptop | tablet | 2in1 | minipc | workstation | server | virtual | aio\r\n"), "{shown}");
        let mut none = Reply::new();
        device_command(b"", facts(), &mut none);
        assert_eq!(text(&none), "device: Unknown PC, found: the firmware does not say\r\nbattery: not known, lid: not known\r\n");
    }

    #[test]
    fn what_helps_to_see_is_asked_for_by_name() {
        let ask = |line: &[u8]| {
            let mut reply = Reply::new();
            access_command(line, facts(), &mut reply);
            (reply.action, text(&reply).to_string())
        };
        let plain = Ease::PLAIN;
        for (line, ease) in [
            (&b"reader on"[..], Ease { reader: true, ..plain }), (b"keys on", Ease { keys: true, ..plain }),
            (b"magnify 300", Ease { zoom: 300, ..plain }), (b"magnify 800%", Ease { zoom: 800, ..plain }), (b"magnify off", plain),
            (b"magnify lens", Ease { look: Look::Glass, ..plain }), (b"magnify strip", Ease { look: Look::Strip, ..plain }),
            (b"voice tr", Ease { language: Language::Turkish, ..plain }), (b"speed 200%", Ease { rate: 200, ..plain }), (b"volume 35", Ease { loud: 35, ..plain }),
            (b"board on", Ease { board: screen_keys::Show::On, ..plain }), (b"board off", Ease { board: screen_keys::Show::Off, ..plain }), (b"board auto", plain),
        ] {
            assert_eq!(ask(line).0, Action::Setup(Setup { ease, ..Setup::PLAIN }), "{line:?}");
        }
        for wrong in [&b"magnify 250"[..], b"magnify", b"magnify 99999999", b"reader", b"keys maybe", b"board", b"board yes", b"voice xx", b"speed 210", b"volume 101", b"volume -1", b"volume"] {
            let (action, shown) = ask(wrong);
            assert!(action == Action::None && shown.contains("access magnify off|150"), "{shown}");
        }
        assert!(ask(b"").1.contains("magnifier 100% on the screen, mouse keys off\r\nreader off, voice en, speed 100%, volume 100% (no sound device: it only writes)\r\n"), "{}", ask(b"").1);
        let mut reply = Reply::new();
        access_command(b"", Facts { sound: true, ..facts() }, &mut reply);
        assert!(!text(&reply).contains("no sound device"));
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
        assert_eq!(shell.line.cursor(), 2);
        shell.input(b"\x1b[F", facts);
        assert_eq!(shell.line.cursor(), 3);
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
        fn start_is_measured(&mut self) -> Result<(), &'static [u8]> {
            if self.kind("not-measured").is_some() { Err(b"it started through a BIOS") } else { Ok(()) }
        }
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
        // As a folder "gone"; where things were is not kept.
        fn trash(&mut self, path: &str) -> Result<(), &'static [u8]> {
            self.rename(path, &format!("gone/{}", path.rsplit('/').next().unwrap()))
        }
        fn put_back(&mut self, name: &str) -> Result<(), &'static [u8]> {
            self.rename(&format!("gone/{name}"), name)
        }
        fn trashed(&mut self, each: &mut dyn FnMut(&str, Option<&str>)) {
            for name in self.0.iter().filter_map(|(path, _)| path.strip_prefix("gone/")) {
                each(name, (name != "b").then_some(name));
            }
        }
        fn empty_trash(&mut self) -> Result<(), &'static [u8]> {
            self.0.retain(|(path, _)| !path.starts_with("gone/"));
            Ok(())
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
    fn hw_tells_what_a_compatibility_report_needs() {
        let mut shell = Shell::new();
        let mut mem = Mem::seeded();
        let (text, ran, _) = run_on(&mut shell, &mut mem, "hw");
        assert_eq!(ran, Some("hw"));
        // Nothing known yet: every field still says so.
        for line in ["  maker: unknown", "  firmware: unknown", "  hypervisor: unknown", "  keyboard: unknown, pointer: unknown", "  iommu: unknown (unknown)", "  clock: unknown, disks: unknown, lint0: unknown", "  build: unknown"] {
            assert!(text.contains(line), "{line}\n{text}");
        }
        let machine = Machine {
            firmware: "uefi",
            cpu: "intel",
            hypervisor: "none",
            keyboard: "none",
            pointer: "none",
            iommu: "off_or_absent",
            iommu_detail: "no_table_cpu_capable",
            iommu_advice: "Devices are off: no VT-d; turn on 'VT-d' in the firmware setup if it has it",
            build: "22a874444b14",
            clock: "none",
            disks: "live",
            lint0: "external",
        };
        let reply = shell.input_on(b"hw\r", || Facts { machine, ..facts() }, &mut mem);
        let text = String::from_utf8(reply.as_bytes().to_vec()).unwrap();
        for line in [
            "  firmware: uefi\r\n",
            "  processor: intel, 4 online\r\n",
            "  hypervisor: none\r\n",
            "  keyboard: none, pointer: none\r\n",
            "  iommu: off_or_absent (no_table_cpu_capable)\r\n",
            "  Devices are off: no VT-d; turn on 'VT-d' in the firmware setup if it has it\r\n",
            "  clock: none, disks: live, lint0: external\r\n",
            "  build: 22a874444b14\r\n",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
    }

    #[test]
    fn trash_moves_lists_puts_back_and_empties() {
        let (mut shell, mut mem) = (Shell::new(), Mem(Vec::new()));
        for line in ["mkdir gone", "touch a", "touch b", "touch empty", "trash a", "trash /b", "trash ./empty"] {
            assert_eq!(run_on(&mut shell, &mut mem, line).0, "", "{line}");
        }
        assert_eq!(run_on(&mut shell, &mut mem, "trash").0, "  a  from /a\r\n  b\r\n  empty  from /empty\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "trash back a"), (String::new(), Some("trash"), Action::None));
        assert_eq!(run_on(&mut shell, &mut mem, "trash none").0, "trash: not_found\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "trash /").0, "trash: not the root\r\n");
        for line in ["trash a b", "trash back a b"] {
            assert_eq!(run_on(&mut shell, &mut mem, line).0, "trash: takes one name\r\n");
        }
        assert_eq!(run_on(&mut shell, &mut mem, "trash empty").0, "");
        assert_eq!(run_on(&mut shell, &mut mem, "trash").0, "  (empty)\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "ls").0, "  gone/  folder\r\n  a  0 B\r\n");
    }

    #[test]
    fn quoted_names_keep_their_spaces() {
        let (mut shell, mut mem) = (Shell::new(), Mem::seeded());
        assert_eq!(run_on(&mut shell, &mut mem, "echo hi there > \"my notes.txt\"").0, "");
        assert_eq!(run_on(&mut shell, &mut mem, "cat \"my notes.txt\"").0, "hi there\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "mkdir \"old files\"").0, "");
        assert_eq!(run_on(&mut shell, &mut mem, "cp \"my notes.txt\" \"old files\"").0, "");
        assert_eq!(run_on(&mut shell, &mut mem, "cat \"old files/my notes.txt\"").0, "hi there\r\n");
        // ls shows such names as they are typed.
        let listed = run_on(&mut shell, &mut mem, "ls").0;
        assert!(listed.contains("  \"my notes.txt\"  9 B\r\n"), "{listed}");
        assert!(listed.contains("  \"old files\"/  folder\r\n"), "{listed}");
        // Unquoted, the same name is two words; an empty pair is no word.
        assert_eq!(run_on(&mut shell, &mut mem, "cat my notes.txt").0, "cat: takes one name\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "rm \"\"").0, "rm: needs a name\r\n");
        // A quote left open runs to the end of the line.
        assert_eq!(run_on(&mut shell, &mut mem, "rm \"my notes.txt").0, "");
        assert_eq!(run_on(&mut shell, &mut mem, "cat \"my notes.txt\"").0, "cat: not_found\r\n");
    }

    #[test]
    fn file_commands_list_walk_and_read_the_volume() {
        let (mut shell, mut mem) = (Shell::new(), Mem::seeded());
        assert_eq!(run_on(&mut shell, &mut mem, "pwd").0, "/\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "ls"), ("  docs/  folder\r\n  hello.txt  2 B\r\n".into(), Some("ls"), Action::None));
        assert_eq!(run_on(&mut shell, &mut mem, "cd docs").0, "");
        assert_eq!(shell.cwd(), "docs");
        assert_eq!(run_on(&mut shell, &mut mem, "pwd").0, "/docs\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "cat readme.txt").0, "line one\r\nline two\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "cat ../hello.txt").0, "hi\r\n");
        assert_eq!(run_on(&mut shell, &mut mem, "ls /").0, "  docs/  folder\r\n  hello.txt  2 B\r\n");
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
    fn date_shows_the_time_here_and_takes_a_zone() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"date\r");
        assert_eq!((reply.ran, reply.action), (Some("date"), Action::None));
        assert!(text(&reply).contains("Sun 2026-12-27 22:05:09 +03:00\r\n"), "{}", text(&reply));
        let reply = typed(&mut shell, b"date zone +10:00\r");
        assert_eq!(reply.action, Action::Zone(600));
        assert!(text(&reply).contains("Mon 2026-12-28 05:05:09 +10:00\r\n"), "{}", text(&reply));
        for bad in [&b"date zone\r"[..], b"date zone 3\r", b"date zone +15:00\r", b"date 2026\r"] {
            let reply = typed(&mut shell, bad);
            assert_eq!(reply.action, Action::None);
            assert!(text(&reply).contains("date, or date zone +HH:MM"));
        }
        let reply = shell.input_with(b"date\r", || Facts { unix: None, ..facts() }, &mut NoVolume, &mut Fake::new());
        assert!(text(&reply).contains("no clock"), "{}", text(&reply));
        assert_eq!(typed(&mut shell, b"dates\r").ran, Some("unknown"));
    }

    #[test]
    fn screens_say_how_they_stand_and_ask_for_a_change() {
        let on = screen_modes::Info { size: Some((1280, 800)), offered: 0b111, millimetres: Some((300, 190)) };
        let both = Facts { screens: [on, screen_modes::Info { millimetres: None, ..on }], ..facts() };
        let ask = |line: &[u8]| {
            let mut reply = Reply::new();
            screens_command(line, both, &mut reply);
            (reply.action, text(&reply).to_string())
        };
        let (action, shown) = ask(b"");
        assert_eq!(action, Action::None);
        assert!(shown.starts_with("screen 1  1280x800  300x190 mm  turn 0\r\nscreen 2  1280x800  turn 0\r\nsecond screen: right, primary: 1, text auto, terminal auto\r\n"), "{shown}");
        for (line, want) in [
            (&b"turn 90"[..], Setup { turns: [Turn::Quarter, Turn::None], ..Setup::PLAIN }),
            (b"turn 2 270", Setup { turns: [Turn::None, Turn::ThreeQuarters], ..Setup::PLAIN }),
            (b"second mirror", Setup { place: Place::Mirror, ..Setup::PLAIN }),
            (b"primary 2", Setup { primary: 1, ..Setup::PLAIN }),
            (b"text 150%", Setup { letters: 150, ..Setup::PLAIN }),
        ] {
            assert_eq!(ask(line), (Action::Setup(want), String::new()));
        }
        for bad in [&b"turn 45"[..], b"turn 3 90", b"second behind", b"primary 0", b"primary 1 2", b"text 110", b"text", b"off"] {
            assert_eq!(ask(bad).0, Action::None);
        }
        // One screen's own scale.
        let mut reply = Reply::new();
        scale_command(b"2 150", both, &mut reply);
        assert_eq!(reply.action, Action::Setup(Setup { scales: [0, 150], ..Setup::PLAIN }));
        let mut reply = Reply::new();
        scale_command(b"2 150", facts(), &mut reply);
        assert_eq!((reply.action, text(&reply)), (Action::None, "no second screen\r\n"));
    }

    #[test]
    fn resolution_lists_the_screens_and_asks_for_a_size() {
        let run = |line: &[u8], facts: Facts| {
            let mut reply = Reply::new();
            resolution_command(line, facts, &mut reply);
            assert_eq!(reply.ran, Some("resolution"));
            (reply.action, text(&reply).to_string())
        };
        let on = screen_modes::Info { size: Some((1280, 800)), offered: 0b111, millimetres: None };
        let both = Facts { screens: [on, screen_modes::Info { size: None, ..on }], ..facts() };
        let list = "screen 1: 1280x800, of 640x480 800x600 1024x768\r\nscreen 2: off, of 640x480 800x600 1024x768\r\n";
        for line in [&b""[..], b"1920x1080", b"off", b"2", b"2 off", b"1 off", b"3 640x480", b"2640x480", b"big"] {
            assert_eq!(run(line, both), (Action::None, list.into()), "{line:?}");
        }
        assert_eq!(run(b"800x600", both), (Action::Resolution(0, Some((800, 600))), "trying 800x600: Enter keeps it, Esc goes back\r\n".into()));
        assert_eq!(run(b"1 800x600", both).0, Action::Resolution(0, Some((800, 600))));
        assert_eq!(run(b"2 640x480", both).0, Action::Resolution(1, Some((640, 480))));
        let lit = Facts { screens: [on; 2], ..facts() };
        assert_eq!(run(b"2 off", lit).0, Action::Resolution(1, None));
        let fixed = Facts { screens: [screen_modes::Info { offered: 0, ..on }, Default::default()], ..facts() };
        assert_eq!(run(b"640x480", fixed), (Action::None, "screen 1: 1280x800, set by the firmware\r\nscreen 2: none\r\n".into()));
        let mut shell = Shell::new();
        assert_eq!(typed(&mut shell, b"resolution\r").ran, Some("resolution"));
        assert_eq!(typed(&mut shell, b"resolutions\r").ran, Some("unknown"));
    }

    #[test]
    fn scale_offers_what_fits_and_asks_for_it() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"scale\r");
        assert_eq!((reply.ran, reply.action), (Some("scale"), Action::None));
        assert!(text(&reply).contains("scale auto | 75 | 100 | 125 | 150\r\nnow auto\r\n"), "{}", text(&reply));
        for (line, percent, size) in [(&b"scale 150\r"[..], 150, "853x533"), (b" scale 100% \r", 100, "1280x800"), (b"scale auto\r", 0, "1280x800")] {
            let reply = typed(&mut shell, line);
            assert_eq!(reply.action, Action::Scale(percent));
            assert!(text(&reply).contains(&format!("interface: {size}\r\n")));
        }
        for bad in [&b"scale 0\r"[..], b"scale 200\r", b"scale 110\r", b"scale 99999\r", b"scale 100 1\r", b"scale big\r"] {
            let reply = typed(&mut shell, bad);
            assert_eq!(reply.action, Action::None);
            assert!(text(&reply).contains("now auto"));
        }
        assert_eq!(typed(&mut shell, b"scales\r").ran, Some("unknown"));
    }

    #[test]
    fn screenshot_asks_the_kernel_for_what_its_words_say() {
        let mut shell = Shell::new();
        let reply = typed(&mut shell, b"screenshot\r");
        assert_eq!((reply.ran, reply.action), (Some("screenshot"), Action::Screenshot(Shot::png(What::All))));
        let reply = typed(&mut shell, b"screenshot window bmp\r");
        assert_eq!(reply.action, Action::Screenshot(Shot { what: What::Window, bmp: true }));
        let reply = typed(&mut shell, b"screenshot now\r");
        assert_eq!((reply.ran, reply.action), (Some("screenshot"), Action::None));
        assert!(text(&reply).contains("usage: screenshot"));
        assert_eq!(typed(&mut shell, b"screenshots\r").action, Action::None);
    }

    #[test]
    fn net_shows_the_network_and_gives_and_takes_consent() {
        #[derive(Default)]
        struct Wired { policy: Policy, network: Option<NetInfo>, connections: Vec<NetConnection>, consent: Vec<(u64, NetConsent)> }
        impl Processes for Wired {
            fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
            fn set_priority(&mut self, _: u64, _: Priority) -> Result<(), &'static str> { Err("no") }
            fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn image(&self, name: &str) -> Option<&'static [u8]> { ["fetch", "ask"].contains(&name).then_some(b"") }
            fn net_policy(&mut self, change: &mut dyn FnMut(&mut Policy) -> bool) {
                let mut policy = self.policy;
                if change(&mut policy) { self.policy = policy; }
            }
            fn network(&mut self, each: &mut dyn FnMut(&NetConnection)) -> Option<NetInfo> {
                self.connections.iter().for_each(|c| each(c));
                self.network
            }
            fn allow_network(&mut self, pid: u64, consent: NetConsent) -> Result<(), &'static str> {
                if pid != 3 { return Err("no such live process"); }
                self.consent.push((pid, consent));
                Ok(())
            }
        }
        let (mut shell, mut mem, mut procs) = (Shell::new(), Mem::seeded(), Wired::default());
        let mut run = |line: &str, procs: &mut Wired| {
            let reply = shell.input_with(format!("{line}\r").as_bytes(), facts, &mut mem, procs);
            String::from_utf8(reply.as_bytes().to_vec()).unwrap()
        };
        assert!(run("net", &mut procs).contains("no network device; everything else works without one\r\n"));
        let mut network = NetInfo { link: false, address: None, gateway: None, dns: None, address6: None, gateway6: None, dns6: None, moved: (0, 0) };
        procs.network = Some(network);
        assert!(run("net", &mut procs).contains("the cable is unplugged\r\n"));
        network.link = true;
        procs.network = Some(network);
        assert!(run("net", &mut procs).contains("waiting for an address\r\n"));
        (network.address, network.gateway, network.dns) = (Some([10, 0, 2, 15]), Some([10, 0, 2, 2]), None);
        procs.network = Some(network);
        assert!(run("net", &mut procs).contains("\naddress 10.0.2.15, gateway 10.0.2.2\r\n"));
        (network.address6, network.dns6) = (Some([0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9]), Some([0xfe; 16]));
        procs.network = Some(network);
        assert!(run("net", &mut procs).contains("10.0.2.2\r\naddress 2001:db8::9, dns fefe:fefe:fefe:fefe:fefe:fefe:fefe:fefe\r\n"));
        network.address = None;
        procs.network = Some(network);
        assert!(run("net", &mut procs).contains("\naddress 2001:db8::9, "));
        procs.connections = [(3, NetState::Connecting, 0), (12, NetState::Open, 1024), (12, NetState::Finished, 0), (13, NetState::Failed, 7)]
            .map(|(pid, state, unsent)| NetConnection { pid, state, unsent }).to_vec();
        let list = run("net", &mut procs);
        for row in ["  PID CONNECTION  UNSENT\r\n", "    3 connecting       0\r\n", "   12 open          1024\r\n",
                    "   12 finished         0\r\n", "   13 failed           7\r\n"] {
            assert!(list.contains(row), "{row:?} in {list:?}");
        }
        assert!(run("net allow 3", &mut procs).contains("network allowed for PID 3 (until exit or a change)\r\n"));
        assert!(run("net deny 3", &mut procs).contains("network denied to PID 3 (until exit or a change)\r\n"));
        assert!(run("net allow 4", &mut procs).contains("net: no such live process\r\n"));
        assert!(run("net serve 3", &mut procs).contains("this network may call PID 3 (until exit or a change)\r\n"));
        assert!(run("net serve 3 all", &mut procs).contains("everybody may call PID 3 (until exit or a change)\r\n"));
        for bad in ["net serve 3 al", "net serve 3 all 4", "net allow 3 all", "net allow", "net allow 0", "net allow x", "net deny 3 4", "net 3", "net up"] {
            assert!(run(bad, &mut procs).contains("net | net allow PID"), "{bad}");
        }
        assert_eq!(procs.consent, [NetConsent::Allow, NetConsent::Deny, NetConsent::Serve, NetConsent::ServeAll].map(|consent| (3, consent)));
        assert!(run("nets", &mut procs).contains("nets"));
        assert!(run("help", &mut procs).contains("net, net allow|deny PID, net serve PID [all]\r\n"));
    }

    use wolfos_model::net_policy::RULES;

    #[test]
    fn net_keeps_what_the_user_decided_for_good() {
        struct Ruled(Policy);
        impl Processes for Ruled {
            fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
            fn set_priority(&mut self, _: u64, _: Priority) -> Result<(), &'static str> { Err("no") }
            fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn image(&self, name: &str) -> Option<&'static [u8]> { ["fetch", "ask"].contains(&name).then_some(b"") }
            fn net_policy(&mut self, change: &mut dyn FnMut(&mut Policy) -> bool) {
                let mut policy = self.0;
                if change(&mut policy) { self.0 = policy; }
            }
        }
        let (mut shell, mut mem, mut procs) = (Shell::new(), Mem::seeded(), Ruled(Policy::load(b"?")));
        let mut run = |line: &str, procs: &mut Ruled| {
            let reply = shell.input_with(format!("{line}\r").as_bytes(), facts, &mut mem, procs);
            (String::from_utf8(reply.as_bytes().to_vec()).unwrap(), reply.action)
        };
        assert!(run("net", &mut procs).0.contains("network.conf cannot be read, so its rules are not known:\r\nthe network is switched off (net on)\r\n"));
        for line in ["net app fetch allow", "net rule block any"] {
            let (said, action) = run(line, &mut procs);
            assert!(said.contains("cannot be read; mend it") && action == Action::None);
        }
        assert_eq!(run("net on", &mut procs).1, Action::Network);
        assert_eq!(procs.0, Policy::new());
        assert!(run("net", &mut procs).0.contains("no network device"));
        assert!(run("net apps", &mut procs).0.contains("every program asks"));
        assert!(run("net rules", &mut procs).0.contains("no rules"));
        for line in ["net app fetch allow", "net app ask serve-all", "net rule block out 10.0.0.0/8 25 for fetch", "net rule allow any", "net off"] {
            let (said, action) = run(line, &mut procs);
            assert!(said.contains("done, and kept in network.conf\r\n") && action == Action::Network, "{said}");
        }
        let (apps, action) = run("net apps", &mut procs);
        assert!(apps.contains("  fetch            allow\r\n  ask              serve-all\r\n") && action == Action::None, "{apps}");
        let rules = run("net rules", &mut procs).0;
        assert!(rules.contains("  1 block out 10.0.0.0/8 25 for fetch\r\n  2 allow any\r\n"), "{rules}");
        assert!(procs.0.off);
        let kept = procs.0;
        for (line, why) in [("net app other allow", "no such built-in program"), ("net rule remove 3", "there is no such rule"), ("net rule remove 0", "there is no such rule"),
            ("net app fetch maybe", "net on | off"), ("net app fetch", "net on | off"), ("net rule block 10.0.0.0/33", "net on | off"), ("net rule", "net on | off"),
            ("net rule remove x", "net on | off"), ("net off now", "net on | off"), ("net help", "net on | off")] {
            let (said, action) = run(line, &mut procs);
            assert!(said.contains(why) && action == Action::None, "{line}: {said}");
        }
        for _ in 2..RULES { assert_eq!(run("net rule block any", &mut procs).1, Action::Network); }
        assert!(run("net rule block any", &mut procs).0.contains("no room for another rule"));
        // The whole list fits one answer.
        assert_eq!(run("net rules", &mut procs).0.matches(" any\r\n").count(), RULES - 1);
        for _ in 2..RULES { run("net rule remove 3", &mut procs); }
        assert_eq!(procs.0, kept);
    }

    #[test]
    fn sound_lists_streams_and_changes_one_program_only() {
        #[derive(Default)]
        struct Loud { readings: Readings, devices: usize, unlisted: usize, streams: Vec<SoundInfo>, device: bool, set: Vec<(u64, SoundChange)>, mic: Vec<(u64, bool)>, stopped: Vec<(DevicePlace, bool)>, troubles: Vec<Trouble>, usb: Vec<wolfos_model::usb_ledger::Entry> }
        impl Processes for Loud {
            fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
            fn set_priority(&mut self, _: u64, _: Priority) -> Result<(), &'static str> { Err("no") }
            fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn image(&self, _: &str) -> Option<&'static [u8]> { None }
            fn microphone(&mut self, pid: u64, allow: bool) -> Result<(), &'static str> {
                self.mic.push((pid, allow));
                Ok(())
            }
            fn sensors(&mut self) -> Readings {
                self.readings
            }
            fn devices(&mut self, each: &mut dyn FnMut(&DeviceInfo)) -> usize {
                for n in 0..self.devices {
                    let dma = Some(if n == 0 { Dma::On } else { Dma::Off });
                    each(&DeviceInfo { at: DevicePlace::Pci((0, n as u8, 0)), ids: Some((0x8086, 0x10d3)), kind: "Ethernet", name: usb_ledger::Name::default(), support: "82574L, held", word: "idle", dma, system: false });
                }
                self.usb.iter().for_each(|entry| each(&DeviceInfo::usb(entry)));
                self.devices + self.usb.len() + self.unlisted
            }
            fn troubles(&mut self, each: &mut dyn FnMut(&Trouble)) {
                self.troubles.iter().for_each(each);
            }
            fn stop_device(&mut self, at: DevicePlace, reset: bool) -> Result<(), &'static str> {
                if matches!(at, DevicePlace::Pci((0, ..))) {
                    return Err("other devices depend on it");
                }
                self.stopped.push((at, reset));
                Ok(())
            }
            fn sounds(&mut self, each: &mut dyn FnMut(&SoundInfo)) -> bool {
                self.streams.iter().for_each(|s| each(s));
                self.device
            }
            fn set_sound(&mut self, pid: u64, change: SoundChange) -> Result<(), &'static str> {
                if pid != 3 { return Err("no such live process"); }
                self.set.push((pid, change));
                Ok(())
            }
        }
        let (mut shell, mut mem, mut procs) = (Shell::new(), Mem::seeded(), Loud::default());
        let mut run = |line: &str, procs: &mut Loud| {
            let reply = shell.input_with(format!("{line}\r").as_bytes(), facts, &mut mem, procs);
            String::from_utf8(reply.as_bytes().to_vec()).unwrap()
        };
        assert!(run("sound", &mut procs).contains("no audio device\r\n"));
        procs.device = true;
        assert!(run("sound", &mut procs).contains("no program plays or records\r\n"));
        procs.streams = vec![
            SoundInfo { pid: 3, recording: false, queued: 1920, xruns: 2, volume: 50, muted: false },
            SoundInfo { pid: 12, recording: true, queued: 0, xruns: 0, volume: 100, muted: true },
        ];
        let list = run("sound", &mut procs);
        assert!(list.contains("  PID STREAM  VOLUME  QUEUED ms  LOST\r\n"), "{list}");
        assert!(list.contains("    3 play        50         10     2\r\n"), "{list}");
        assert!(list.contains("   12 record   muted          0     0\r\n"), "{list}");
        assert!(run("sound 3 40", &mut procs).contains("sound of PID 3: volume 40\r\n"));
        assert!(run("sound 3 mute", &mut procs).contains("sound of PID 3: muted\r\n"));
        assert!(run("sound 3 unmute", &mut procs).contains("sound of PID 3: unmuted\r\n"));
        assert!(run("sound 4 40", &mut procs).contains("sound: no such live process\r\n"));
        for bad in ["sound 3", "sound 3 101", "sound 0 5", "sound x 5", "sound 3 5 6", "sound 3 loud"] {
            assert!(run(bad, &mut procs).contains("sound | sound PID 0-100"), "{bad}");
        }
        assert_eq!(procs.set, [(3, SoundChange::Volume(40)), (3, SoundChange::Mute(true)), (3, SoundChange::Mute(false))]);
        run("mic allow 3", &mut procs);
        run("mic deny 3", &mut procs);
        assert_eq!(procs.mic, [(3, true), (3, false)]);
        assert!(run("camera allow 3", &mut procs).contains("camera: camera consent unavailable\r\n"));
        assert!(run("camera allow", &mut procs).contains("camera allow PID | camera deny PID"));
        assert!(run("devices", &mut procs).contains("no devices here\r\n"));
        assert!(run("bluetooth", &mut procs).contains("bluetooth: there is no Bluetooth adapter\r\n"));
        for (words, ask) in [
            ("", Some(BluetoothAsk::List)), ("find", Some(BluetoothAsk::Find)), ("pair 2", Some(BluetoothAsk::Pair(2))),
            ("forget  1", Some(BluetoothAsk::Forget(1))), ("pair 0", None), ("pair", None), ("pair x", None), ("finds", None),
        ] {
            assert_eq!(BluetoothAsk::parse(words.as_bytes()), ask, "{words}");
        }
        assert!(run("sensors", &mut procs).contains("this machine tells of no battery, temperature or fan\r\n"));
        let battery = wolfos_model::power_sensors::Battery {
            design: Some(50000), full: Some(40000), cycles: Some(310), flow: Flow::Discharging, rate: Some(10000), remaining: Some(22800),
            ..Default::default()
        };
        procs.readings.batteries = [Some(battery), Some(Default::default())];
        (procs.readings.adapter, procs.readings.lid_open) = (Some(false), Some(true));
        procs.readings.zones[0] = Some(wolfos_model::power_sensors::Zone { name: *b"THM_", now: 415, passive: None, critical: None });
        procs.readings.zones[1] = Some(wolfos_model::power_sensors::Zone { name: *b"THM1", now: -5, passive: None, critical: None });
        procs.readings.fans = [Some(Fan { speed: Some(2300), running: Some(true) }), Some(Fan { speed: None, running: Some(false) }), Some(Fan::default()), None];
        let (tell, action) = {
            let reply = Shell::new().input_with(b"power\r", facts, &mut NoVolume, &mut procs);
            (text(&reply).to_string(), reply.action)
        };
        assert!(action == Action::None && tell.contains("power: Balanced, "), "{tell}");
        assert!(tell.contains("screen: dim after ") && tell.contains("lid closed: Screen off\r\n"), "{tell}");
        let mut chosen = |words: &str| Shell::new().input_with(format!("{words}\r").as_bytes(), facts, &mut NoVolume, &mut procs).action;
        assert_eq!(chosen("power saver"), Action::Setup(Setup { power: power_policy::Profile::Saver, ..Setup::PLAIN }));
        assert_eq!(chosen("power lid sleep"), Action::Setup(Setup { lid: power_policy::Lid::Sleep, ..Setup::PLAIN }));
        assert_eq!(chosen("power hibernate unprotected"), Action::Setup(Setup { exposed: true, ..Setup::PLAIN }));
        assert_eq!(chosen("power hibernate off"), Action::Setup(Setup::PLAIN));
        assert_eq!(chosen("power hibernate on"), Action::None);
        assert_eq!(chosen("power lid hibernate"), Action::Setup(Setup { lid: power_policy::Lid::Hibernate, ..Setup::PLAIN }));
        assert_eq!(chosen("power lid off"), Action::Setup(Setup { lid: power_policy::Lid::PowerOff, ..Setup::PLAIN }));
        for wrong in ["power fast", "power lid", "power saver now", "power lid off now"] {
            assert_eq!(chosen(wrong), Action::None, "{wrong}");
        }
        let said = run("sensors", &mut procs);
        assert!(said.contains(
            "Battery 1   57%, in use\r\n  2:16 h until empty\r\n  health 80%, 310 cycles\r\nBattery 2   level not known\r\n\
             Charger     not connected\r\nLid         open\r\nHeat THM    41.5 C\r\nHeat THM1   -0.5 C\r\n\
             Fan 1       2300 turns a minute\r\nFan 2       off\r\n"
        ), "{said}");
        procs.devices = 14;
        let first = run("devices", &mut procs);
        assert!(first.contains("\r\n00:09.0 8086:10d3 Ethernet                  82574L, held\r\nmore: devices 2\r\n"), "{first}");
        assert!(!first.contains("00:0a.0"));
        assert!(first.contains("\r\n00:00.0 8086:10d3 Ethernet                  82574L, held, DMA ON\r\n"), "{first}");
        let second = run("devices 2", &mut procs);
        assert!(second.contains("00:0a.0") && second.contains("00:0d.0") && !second.contains("more"), "{second}");
        assert!(run("devices 3", &mut procs).contains("no devices here\r\n"));
        procs.unlisted = 5;
        assert!(run("devices 2", &mut procs).contains("5 more were found and are not listed\r\n"));
        for bad in ["devices stop", "devices stop 01:00", "devices stop 01:00.0 now", "devices 0", "devices x", "devices 1 2", "devices 99999999999999999999999", "devices stop usb", "devices stop usb1.16", "devices error"] {
            assert!(run(bad, &mut procs).contains("devices [PAGE] | devices errors\r\ndevices stop|reset BB:DD.F|usbN[.N]\r\n"), "{bad}");
        }
        for (line, said) in [("devices stop 01:00.0", "switched off: it can be taken out\r\n"), ("devices reset 01:00.0", "reset and switched off\r\n"), ("devices stop 00:1f.0", "devices: other devices depend on it\r\n"),
            ("devices stop usb3.2", "switched off: it can be taken out\r\n"), ("devices reset usb3.2", "it is looked at anew\r\n")] {
            assert!(run(line, &mut procs).contains(said), "{line}");
        }
        let port = DevicePlace::parse(b"usb3.2").unwrap();
        assert_eq!(procs.stopped, [(DevicePlace::Pci((1, 0, 0)), false), (DevicePlace::Pci((1, 0, 0)), true), (port, false), (port, true)]);
        // USB devices come after the board's own.
        let DevicePlace::Usb(port) = port else { panic!() };
        let entry = wolfos_model::usb_ledger::Entry { port, ids: Some((0x627, 1)), kind: "keyboard", name: usb_ledger::Name::from_descriptor(&[8, 3, b'K', 0, b'e', 0, b'y', 0]), ..Default::default() };
        procs.usb = vec![entry, wolfos_model::usb_ledger::Entry { ids: None, name: usb_ledger::Name::default(), kind: "device", state: wolfos_model::usb_ledger::State::Failed("port_reset_timeout"), ..entry }];
        let said = run("devices 2", &mut procs);
        assert!(said.contains("\r\nusb3.2 0627:0001 keyboard, Key, in use\r\nusb3.2 device, port reset timeout\r\n"), "{said}");
        // Twelve lines as long as they get are not cut.
        procs.usb = vec![wolfos_model::usb_ledger::Entry { name: usb_ledger::Name::from_descriptor(&[[58, 3].as_slice(), &[b'x', 0].repeat(28)].concat()), kind: "smart card reader", state: wolfos_model::usb_ledger::State::LetGo, ..entry }; 10];
        (procs.devices, procs.unlisted) = (0, 0);
        assert_eq!(run("devices", &mut procs).matches("let go, can be pulled out\r\n").count(), 10);
        assert!(run("devices errors", &mut procs).contains("no device had trouble\r\n"));
        let trouble = Trouble { second: 75, what: wolfos_model::usb_ledger::What::Usb(port), why: "transfer_timeout", times: 1 };
        procs.troubles = vec![trouble, Trouble { second: 3700, what: wolfos_model::usb_ledger::What::Disk, why: "unplugged", times: 3 }];
        let said = run("devices errors", &mut procs);
        assert!(said.contains("\r\n   1:15  usb3.2: transfer timeout\r\n  61:40  disk: unplugged, 3 times\r\n"), "{said}");
        assert!(run(&format!("devices {}", usize::MAX), &mut procs).contains("no devices here\r\n"));
        // The help still fits one reply, its last line included.
        assert!(run("help", &mut procs).contains("sound [PID 0-100|mute|unmute]\r\n"));
        assert!(run("help", &mut procs).contains("Ctrl-L clears\r\n"));
        assert!(run("sounds", &mut procs).contains("sounds"));
    }

    #[test]
    fn energy_tells_who_used_the_most_and_never_makes_a_number_up() {
        struct Meter(Vec<ProcInfo>, bool);
        impl Processes for Meter {
            fn sensors(&mut self) -> Readings {
                let battery = wolfos_model::power_sensors::Battery { flow: Flow::Discharging, rate: Some(10_450), remaining: Some(1), ..Default::default() };
                Readings { batteries: [self.1.then_some(battery), None], ..Readings::default() }
            }
            fn watts(&mut self) -> Option<u32> { self.1.then_some(12_340) }
            fn joules(&mut self, pid: u64) -> Option<u64> { self.1.then_some(pid * 1500) }
            fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn image(&self, _: &str) -> Option<&'static [u8]> { None }
            fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
            fn set_priority(&mut self, _: u64, _: Priority) -> Result<(), &'static str> { Err("no") }
            fn each(&mut self, each: &mut dyn FnMut(&ProcInfo)) { self.0.iter().for_each(each) }
        }
        let info = |pid, ticks| ProcInfo { pid, name: ProcName::new("spin"), state: ProcState::Ready, ticks, syscalls: 0, frames: 0, priority: Priority::Normal, cpu: 0, affinity: 1, migrations: 0 };
        let programs: Vec<ProcInfo> = (1..=10).map(|pid| info(pid, pid * 37)).collect();
        let ask = |measured| {
            let mut procs = Meter(programs.clone(), measured);
            text(&Shell::new().input_with(b"energy\r", facts, &mut NoVolume, &mut procs)).to_string()
        };
        let said = ask(true);
        assert!(said.contains("the machine, from its battery: 10.4 W\r\nthe processors: 12.3 W\r\n   10 "), "{said}");
        assert!(said.contains(" 3.7 s, about 15.0 J\r\n    9 ") && said.lines().count() == 12, "{said}");
        let said = ask(false);
        assert!(said.contains("the processors: not measured on this machine\r\n") && !said.contains(" W") && !said.contains(" J"), "{said}");
    }

    #[test]
    fn a_language_is_chosen_for_what_is_written_and_spoken() {
        let ask = |line: &str| {
            let mut reply = Shell::new().input(line.as_bytes(), facts);
            let action = core::mem::replace(&mut reply.action, Action::None);
            (action, text(&reply).to_string())
        };
        assert!(ask("language\r").1.contains("language: en (English)\r\n"));
        let turkish = Setup { words: Language::Turkish, ease: Ease { language: Language::Turkish, ..Ease::PLAIN }, ..Setup::PLAIN };
        assert_eq!(ask("language tr\r").0, Action::Setup(turkish));
        assert_eq!(ask("language en\r").0, Action::Setup(Setup::PLAIN));
        for wrong in ["language xx\r", "language tr en\r"] {
            let (action, said) = ask(wrong);
            assert!(action == Action::None && said.contains("language en | tr\r\n"), "{wrong}");
        }
    }

    #[test]
    fn brightness_is_set_only_where_there_is_such_a_screen() {
        let ask = |line: &str, panel: Option<u8>, bright| {
            let mut shell = Shell::new();
            let setup = Setup { bright, ..Setup::PLAIN };
            let mut reply = shell.input(line.as_bytes(), || Facts { panel: panel.map(|level| panel_light::Now { level, darker: 70, brighter: 90 }), setup, ..facts() });
            let action = core::mem::replace(&mut reply.action, Action::None);
            (action, text(&reply).to_string())
        };
        let set = |bright| Action::Setup(Setup { bright, ..Setup::PLAIN });
        assert!(ask("brightness\r", None, 0).1.contains("no screen of this machine lets it be set"));
        assert_eq!(ask("brightness 50\r", None, 0).0, Action::None);
        assert!(ask("brightness\r", Some(80), 0).1.contains("brightness: 80%, as the firmware left it\r\n"));
        assert!(ask("brightness\r", Some(80), 80).1.contains("brightness: 80%\r\n"));
        for (line, bright) in [("brightness 5\r", 5), ("brightness 100\r", 100), ("brightness up\r", 90), ("brightness down\r", 70)] {
            assert_eq!(ask(line, Some(80), 0).0, set(bright), "{line}");
        }
        assert_eq!(ask("brightness auto\r", Some(80), 20).0, set(0));
        for wrong in ["0", "101", "-5", "half", "5 5"] {
            let (action, said) = ask(&format!("brightness {wrong}\r"), Some(80), 0);
            assert!(action == Action::None && said.contains("1 to 100"), "{wrong}: {said}");
        }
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

    /// One file, not in memory until asked for `late` times more.
    struct Slow {
        late: usize,
        asked: Vec<(String, bool)>,
        fails: bool,
    }

    impl Volume for Slow {
        fn checked(&mut self) -> bool {
            self.settled()
        }
        fn settled(&mut self) -> bool {
            let late = self.late > 0;
            self.late -= usize::from(late);
            !late
        }
        fn settle(&mut self) -> Result<(), &'static [u8]> {
            assert_eq!(self.late, 0, "it would wait");
            if self.fails { Err(b"io") } else { Ok(()) }
        }
        fn eject(&mut self) -> Result<(), &'static [u8]> {
            self.settle()
        }
        fn ready(&mut self, path: &str, copies: bool) -> bool {
            self.asked.push((path.into(), copies));
            let late = self.late > 0;
            self.late -= usize::from(late);
            !late
        }
        fn list(&mut self, _: &str, _: &mut dyn FnMut(&str, bool, u64)) -> Result<(), &'static [u8]> { Ok(()) }
        fn kind(&mut self, _: &str) -> Option<bool> { Some(false) }
        fn read(&mut self, _: &str, out: &mut [u8]) -> Result<usize, &'static [u8]> {
            out[..4].copy_from_slice(b"text");
            Ok(4)
        }
        fn write(&mut self, _: &str, _: &[u8]) -> Result<(), &'static [u8]> { Ok(()) }
        fn make_folder(&mut self, _: &str) -> Result<(), &'static [u8]> { Ok(()) }
        fn remove(&mut self, _: &str) -> Result<(), &'static [u8]> { Ok(()) }
        fn rename(&mut self, _: &str, _: &str) -> Result<(), &'static [u8]> { Ok(()) }
        fn copy(&mut self, _: &str, _: &str) -> Result<(), &'static [u8]> { Ok(()) }
    }

    #[test]
    fn disk_sync_and_eject_wait_without_holding_the_desktop() {
        for (line, fails, ran, said) in [
            ("disk sync\r", false, "disk_sync", "every change is on the disk\r\n"),
            ("disk sync\r", true, "disk_sync_failed", "disk sync: io\r\n"),
            ("disk eject\r", false, "disk_eject", "it can be taken out"),
            ("disk eject\r", true, "disk_eject", "disk eject: io\r\n"),
        ] {
            let (mut shell, mut disk) = (Shell::new(), Slow { late: 2, asked: Vec::new(), fails });
            assert_eq!(shell.input_on(line.as_bytes(), facts, &mut disk).ran, None);
            assert!(!shell.may_go_on(&mut disk));
            assert!(shell.may_go_on(&mut disk));
            let reply = shell.go_on(facts, &mut disk, &mut NoProcesses);
            assert_eq!(reply.ran, Some(ran));
            assert!(text(&reply).contains(said), "{}", text(&reply));
        }
        // What `disk` says of it.
        for (progress, said) in [
            (Progress { given: 3, kept: 1, failed: false }, "still writing"),
            (Progress { given: 3, kept: 1, failed: true }, "FAILED"),
        ] {
            let mut disk = Disk(Vec::new(), Some(Storage { persistent: true, kib: 256, progress, spare_sectors: None, system: None }));
            let reply = Shell::new().input_on(b"disk\r", facts, &mut disk);
            assert!(text(&reply).contains(said), "{}", text(&reply));
        }
    }

    #[test]
    fn a_line_whose_file_is_still_on_the_disk_runs_later() {
        let mut shell = Shell::new();
        let mut disk = Slow { late: 2, asked: Vec::new(), fails: false };
        let reply = shell.input_on(b"cat a.txt\r", facts, &mut disk);
        assert_eq!((reply.as_bytes(), reply.ran), (&b"cat a.txt\r\n"[..], None));
        // Nothing typed meanwhile is taken, as while a program runs.
        assert_eq!(shell.input_on(b"ls\r", facts, &mut disk).as_bytes(), b"");
        assert!(!shell.may_go_on(&mut disk));
        assert!(shell.may_go_on(&mut disk));
        let reply = shell.go_on(facts, &mut disk, &mut NoProcesses);
        assert!(reply.as_bytes().starts_with(b"text\r\n") && reply.as_bytes().ends_with(PROMPT) && reply.ran == Some("cat"));
        assert!(!shell.may_go_on(&mut disk));
        assert_eq!(shell.go_on(facts, &mut disk, &mut NoProcesses).as_bytes(), b"");
        // Ctrl-C gives it up.
        disk.late = 1;
        shell.input_on(b"cat a.txt\r", facts, &mut disk);
        assert_eq!(shell.input_on(b"\x03", facts, &mut disk).as_bytes(), [b"^C\r\n", PROMPT].concat());
        assert!(!shell.may_go_on(&mut disk) && shell.line().is_empty());
        // Which lines read what.
        disk.asked.clear();
        for line in ["cp \"a b\" c", "run apps/x.elf 1", "run hello", "edit n", "open p.png", "pkg info q.wpkg", "pkg list", "rm r", "ls", "cat"] {
            shell.input_on(format!("{line}\r").as_bytes(), facts, &mut disk);
        }
        let asked: Vec<_> = disk.asked.iter().map(|(path, copies)| (path.as_str(), *copies)).collect();
        assert_eq!(asked, [("a b", true), ("apps/x.elf", false), ("n", false), ("p.png", false), ("q.wpkg", false)]);
    }

    const PROGRAMS: Programs = &[("hello", "prints a greeting"), ("spin", "loops")];

    /// Processes kept in a list, as the kernel's table would.
    struct Fake {
        list: Vec<ProcInfo>,
        next: u64,
        refuse: Option<&'static str>,
        /// The arguments each spawn was given.
        args: Vec<Vec<u8>>,
    }

    impl Fake {
        fn new() -> Self {
            Self { list: Vec::new(), next: 1, refuse: None, args: Vec::new() }
        }
    }

    impl Processes for Fake {
        fn spawn(&mut self, name: &str, args: &[u8]) -> Result<u64, &'static str> {
            self.args.push(args.to_vec());
            if let Some(why) = self.refuse {
                return Err(why);
            }
            let pid = self.next;
            self.next += 1;
            let name = ProcName::new(name);
            self.list.push(ProcInfo {
                pid,
                name,
                state: ProcState::Ready,
                ticks: 0,
                syscalls: 0,
                frames: 7,
                priority: Priority::Normal,
                cpu: 0,
                affinity: 1,
                migrations: 0,
            });
            Ok(pid)
        }
        fn spawn_file(&mut self, name: &str, path: &str, volume: &mut dyn Volume, args: &[u8]) -> Result<u64, &'static str> {
            let mut buf = [0u8; 64];
            let n = volume.read(path, &mut buf).map_err(|_| "cannot read the file")?;
            if !buf[..n].starts_with(b"\x7fELF") {
                return Err("not an ELF file");
            }
            self.spawn(name, args)
        }
        fn image(&self, name: &str) -> Option<&'static [u8]> {
            (name == "hello").then_some(&b"\x7fELF hello"[..])
        }
        fn kill(&mut self, pid: u64) -> Result<(), &'static str> {
            let p = self.list.iter_mut().find(|p| p.pid == pid && !matches!(p.state, ProcState::Ended(_)));
            p.map(|p| p.state = ProcState::Ended(RunEnd::Killed)).ok_or("no such process")
        }
        fn set_priority(&mut self, pid: u64, priority: Priority) -> Result<(), &'static str> {
            let p = self.list.iter_mut().find(|p| p.pid == pid && !matches!(p.state, ProcState::Ended(_)));
            p.map(|p| p.priority = priority).ok_or("no such process")
        }
        fn set_affinity(&mut self, pid: u64, mask: u64) -> Result<(), &'static str> {
            if mask == 0 || mask >> 2 != 0 {
                return Err("that mask allows no CPU that runs programs");
            }
            let p = self.list.iter_mut().find(|p| p.pid == pid && !matches!(p.state, ProcState::Ended(_)));
            p.map(|p| p.affinity = mask).ok_or("no such process")
        }
        fn painted(&mut self) -> (u64, u64) {
            (40, 10_000)
        }
        fn gpu(&mut self, screen: usize) -> Report {
            let card = Report { name: "rage128", memory: 64 << 20, engine: true, beside: true, fills: 2, copies: 30, pixels: 5_400_000, resets: 1, shown: 28, untimed: 3, moved: 7, ..Report::default() };
            use wolfos_model::display_features::{Hdr, Vrr};
            let hdr = Hdr { pq: true, hlg: true, peak: Some(993_046), ..Hdr::default() };
            let screen_1 = Features { refresh: Some(143_998), range: Some((48, 144)), vrr: Some((Vrr::Adaptive, 48, 144)), hdr: Some(hdr) };
            if screen == 0 { card } else { Report { name: "bochs", memory: 16 << 20, screen: screen_1, ..Report::default() } }
        }
        fn smp(&mut self) -> Option<SmpReport> {
            let mut report = SmpReport { moves: 3, recalls: 2, rounds: 1, acks: 2, tlb: "pcid", fpu: "fxsr", warm: 40, cold: 3, ..SmpReport::default() };
            report.cores[0] = CoreReport { state: CoreState::Boot, runnable: 0, busy: 5, waiting: 0 };
            report.cores[1] = CoreReport { state: CoreState::Online, runnable: 2, busy: 100, waiting: 75 };
            report.cores[2] = CoreReport { state: CoreState::Quarantined, runnable: 0, busy: 0, waiting: 0 };
            Some(report)
        }
        fn each(&mut self, each: &mut dyn FnMut(&ProcInfo)) {
            for p in &self.list {
                each(p);
            }
        }
        fn package(&mut self, op: PackageOp, _: &mut dyn Volume, out: &mut dyn FnMut(&[u8])) -> Result<(), &'static str> {
            match op {
                PackageOp::Remove("busy") => Err("not installed"),
                op => {
                    out(format!("{op:?}\r\n").as_bytes());
                    Ok(())
                }
            }
        }
    }

    fn line(shell: &mut Shell, procs: &mut Fake, text: &str) -> Reply {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(b'\r');
        shell.input_with(&bytes, facts, &mut NoVolume, procs)
    }

    #[test]
    fn priorities_double_their_slices_and_every_core_state_has_a_name() {
        // ADR-0346: each step up runs twice the slices in a round.
        assert_eq!([Priority::Low, Priority::Normal, Priority::High].map(Priority::weight), [1, 2, 4]);
        let states = [CoreState::Absent, CoreState::Boot, CoreState::Online, CoreState::Parked, CoreState::Quarantined];
        assert_eq!(states.map(CoreState::name), ["-", "boot", "online", "parked", "fault"]);
    }

    #[test]
    fn gpu_tells_what_shows_each_screen_and_what_it_could() {
        let mut shell = Shell::new();
        let reply = line(&mut shell, &mut Fake::new(), "gpu");
        assert_eq!(reply.ran, Some("gpu"));
        let said = text(&reply);
        for part in [
            "screen 1: rage128, 64 MiB, 2D engine without DMA\r\n  filled 2, copied 30, 5 million pixels, reset 1\r\n",
            "  shown at refreshes 25, without one 3, windows moved 7\r\n", "screen 2: bochs, 16 MiB, pixels moved by the CPU\r\n  screen prefers 144 Hz, takes 48-144\r\n  could vary 48-144 Hz by Adaptive-Sync (not used)\r\n  could show HDR by PQ and HLG, 993 cd/m2 (not used)\r\n",
            "the CPU painted 40 changes, 250 us each\r\nprograms draw with the CPU",
        ] {
            assert!(said.contains(part), "{said}");
        }
        // A plain desktop says nothing of screens it doesn't know.
        assert!(!text(&shell.input_with(b"gpu\r", facts, &mut NoVolume, &mut NoProcesses)).contains("screen 1"));
    }

    #[test]
    fn smp_shows_each_processor_and_what_moved() {
        let mut shell = Shell::new();
        let mut procs = Fake::new();
        let reply = line(&mut shell, &mut procs, "smp");
        assert_eq!(reply.ran, Some("smp"));
        assert!(text(&reply).contains(concat!(
            "  CPU STATE   QUEUE BUSY WAIT\r\n",
            "    0 boot        0   5%   0%\r\n",
            "    1 online      2 100%  75%\r\n",
            "    2 fault       0   0%   0%\r\n",
            "  moves 3, recalls 2, tlb rounds 1 (2 acks)\r\n",
            "  tlb pcid (40 slices kept entries, 3 dropped), fpu fxsr\r\n",
        )), "{}", text(&reply));
        // A desktop without processors to report says so.
        let reply = shell.input_with(b"smp\r", facts, &mut NoVolume, &mut NoProcesses);
        assert!(text(&reply).contains("smp: no processor report"));
    }

    #[test]
    fn taskset_sets_a_processs_cpus() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let mut procs = Fake::new();
        line(&mut shell, &mut procs, "run spin &");
        for (cmd, mask, words) in [("taskset 1 0x2", 2, "[1] affinity 0x2"), ("taskset 1 3", 3, "[1] affinity 0x3")] {
            let reply = line(&mut shell, &mut procs, cmd);
            assert_eq!(reply.ran, Some("taskset"));
            assert!(text(&reply).contains(words), "{}", text(&reply));
            assert_eq!(procs.list[0].affinity, mask);
        }
        for (cmd, words) in [
            ("taskset 1 0x4", "taskset: that mask allows no CPU"),
            ("taskset 1 0", "taskset: that mask allows no CPU"),
            ("taskset 9 1", "taskset: no such process"),
            ("taskset 1 0x", "give a process id and a CPU mask"),
            ("taskset 1 zz", "give a process id and a CPU mask"),
            ("taskset 1", "give a process id and a CPU mask"),
            ("taskset 1 1 1", "give a process id and a CPU mask"),
        ] {
            let reply = line(&mut shell, &mut procs, cmd);
            assert!(text(&reply).contains(words), "{cmd}: {}", text(&reply));
        }
        assert_eq!(procs.list[0].affinity, 3);
    }

    #[test]
    fn run_lists_programs_and_starts_in_the_foreground_or_background() {
        let mut shell = Shell::new();
        let mut procs = Fake::new();
        let reply = line(&mut shell, &mut procs, "run");
        assert!(text(&reply).contains("no programs"));
        shell.set_programs(PROGRAMS);
        let reply = line(&mut shell, &mut procs, "run");
        assert!(text(&reply).contains("  hello   prints a greeting\r\n  spin    loops\r\n"));
        // Background: the pid, then the prompt at once.
        let reply = line(&mut shell, &mut procs, "run spin &");
        assert_eq!((reply.ran, reply.action), (Some("run"), Action::None));
        assert!(text(&reply).contains("[1] spin started\r\n"));
        assert!(reply.as_bytes().ends_with(PROMPT));
        assert_eq!(shell.foreground(), None);
        // Foreground: the prompt waits.
        let reply = line(&mut shell, &mut procs, "  run   hello  ");
        assert_eq!((reply.ran, reply.action), (Some("run"), Action::Wait));
        assert!(!reply.as_bytes().ends_with(PROMPT));
        assert_eq!(shell.foreground(), Some(2));
        assert_eq!(procs.list.len(), 2);
    }

    #[test]
    fn run_refuses_unknown_names_and_reports_spawn_refusals() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let mut procs = Fake::new();
        // ("run hello spin" is hello with the argument spin since ADR-0344.)
        for text_line in ["run hell", "run hello2", "run ../hello", "run &"] {
            let reply = line(&mut shell, &mut procs, text_line);
            assert_eq!((reply.ran, reply.action), (Some("run"), Action::None), "{text_line}");
            assert!(text(&reply).contains("no program named"), "{text_line}");
        }
        assert!(procs.list.is_empty());
        procs.refuse = Some("too many processes");
        let reply = line(&mut shell, &mut procs, "run hello");
        assert!(text(&reply).contains("run: too many processes\r\n"));
        assert!(reply.as_bytes().ends_with(PROMPT));
        assert_eq!(shell.foreground(), None);
        assert_eq!(line(&mut shell, &mut procs, "runner").ran, Some("unknown"));
    }

    #[test]
    fn run_starts_a_file_for_another_system_with_what_runs_those() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let (mut mem, mut procs) = (Mem::seeded(), Fake::new());
        mem.0.push(("notes".into(), None));
        for file in ["notes/Setup.exe", "notes/hello", "notes/plain"] {
            mem.0.push((file.into(), Some(b"MZ".to_vec())));
        }
        let mut run = |line: &str, procs: &mut Fake| {
            let reply = shell.input_with(format!("{line}\r").as_bytes(), facts, &mut mem, procs);
            (String::from_utf8(reply.as_bytes().to_vec()).unwrap(), reply.action)
        };
        let (said, action) = run("run notes/Setup.exe /S two &", &mut procs);
        assert!(said.contains("[1] win started"), "{said}");
        assert_eq!((action, procs.args.pop().unwrap().as_slice()), (Action::None, &b"/notes/Setup.exe\0/S\0two\0"[..]));
        run("cd notes", &mut procs);
        run("run ./Setup.exe &", &mut procs);
        assert_eq!(procs.args.pop().unwrap(), b"/notes/Setup.exe\0");
        // A file nothing runs, a folder and one that is not there start nothing.
        for name in ["plain", "/notes", "none.exe"] {
            assert!(run(&format!("run {name}"), &mut procs).0.contains("no program named"), "{name}");
        }
        // What WolfOS brings is not hidden by a file of its name.
        assert!(run("run hello &", &mut procs).0.contains("] hello started"));
        assert_eq!(procs.list.len(), 3);
        // `open` does the same.
        assert_eq!(run("open Setup.exe", &mut procs).1, Action::Show("win"));
    }

    #[test]
    fn foreground_waits_takes_only_ctrl_c_and_ends_with_the_prompt() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let mut procs = Fake::new();
        line(&mut shell, &mut procs, "run spin");
        assert_eq!(shell.foreground(), Some(1));
        // Typing is ignored while it runs.
        assert!(shell.input_with(b"ls\r", facts, &mut NoVolume, &mut procs).as_bytes().is_empty());
        let reply = shell.input_with(b"\x03", facts, &mut NoVolume, &mut procs);
        assert_eq!(text(&reply), "^C\r\n");
        assert_eq!(procs.list[0].state, ProcState::Ended(RunEnd::Killed));
        // Still waiting: the end report brings the prompt back.
        assert_eq!(shell.foreground(), Some(1));
        let mut info = procs.list[0];
        info.syscalls = 0;
        info.ticks = 12;
        let reply = shell.ended(&info);
        assert_eq!(
            text(&reply),
            format!("[1] spin was killed\r\n  0 system calls, 12 ticks at CPL3, 7 frames freed\r\n{}",
                core::str::from_utf8(PROMPT).unwrap()),
        );
        assert_eq!(shell.foreground(), None);
        assert_eq!(line(&mut shell, &mut procs, "ps").ran, Some("ps"));
    }

    #[test]
    fn ctrl_c_for_a_process_already_gone_stops_waiting() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let mut procs = Fake::new();
        line(&mut shell, &mut procs, "run hello");
        procs.list.clear();
        let reply = shell.input_with(b"\x03", facts, &mut NoVolume, &mut procs);
        assert!(reply.as_bytes().ends_with(PROMPT));
        assert_eq!(shell.foreground(), None);
    }

    #[test]
    fn ps_and_kill_use_the_process_table() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let mut procs = Fake::new();
        assert!(text(&line(&mut shell, &mut procs, "ps")).contains("(no processes)"));
        line(&mut shell, &mut procs, "run spin &");
        line(&mut shell, &mut procs, "run hello &");
        procs.list[0].ticks = 345;
        procs.list[0].syscalls = 0;
        procs.list[1].state = ProcState::Sleeping;
        procs.list[1].syscalls = 12;
        let reply = line(&mut shell, &mut procs, "ps");
        assert!(text(&reply).contains(
            "  PID NAME     STATE      CPU  CALLS PRIORITY\r\n    1 spin     ready      345      0 normal\r\n    2 hello    sleeping     0     12 normal\r\n"
        ), "{}", text(&reply));
        // nice changes how much of the CPU a live process gets.
        let reply = line(&mut shell, &mut procs, "nice 2 high");
        assert_eq!(reply.ran, Some("nice"));
        assert!(text(&reply).contains("[2] priority high\r\n"));
        assert_eq!(procs.list[1].priority, Priority::High);
        assert!(text(&line(&mut shell, &mut procs, "ps")).contains("    2 hello    sleeping     0     12 high\r\n"));
        for (cmd, words) in [("nice 9 low", "nice: no such process"), ("nice 2 urgent", "give a process id and"),
                             ("nice 2", "give a process id and"), ("nice x low", "give a process id and"),
                             ("nice 2 low extra", "give a process id and")] {
            assert!(text(&line(&mut shell, &mut procs, cmd)).contains(words), "{cmd}");
        }
        assert_eq!(procs.list[1].priority, Priority::High);
        let reply = line(&mut shell, &mut procs, "kill 1");
        assert_eq!(reply.ran, Some("kill"));
        assert_eq!(procs.list[0].state, ProcState::Ended(RunEnd::Killed));
        for (cmd, words) in [("kill 1", "kill: no such process"), ("kill 99", "kill: no such process"),
                             ("kill x", "give a process id"), ("kill -1", "give a process id")] {
            assert!(text(&line(&mut shell, &mut procs, cmd)).contains(words), "{cmd}");
        }
    }

    #[test]
    fn ended_reports_each_end_and_background_ends_keep_the_line() {
        let mut shell = Shell::new();
        shell.set_programs(PROGRAMS);
        let mut procs = Fake::new();
        line(&mut shell, &mut procs, "run hello &");
        shell.input_with(b"ec", facts, &mut NoVolume, &mut procs);
        let mut info = procs.list[0];
        for (state, words) in [
            (ProcState::Ended(RunEnd::Exited(0)), "[1] hello exited with status 0"),
            (ProcState::Ended(RunEnd::Exited(42)), "exited with status 42"),
            (ProcState::Ended(RunEnd::Fault { vector: 14, rip: 0x401020 }), "stopped by a page fault at 0x0000000000401020"),
            (ProcState::Ended(RunEnd::Fault { vector: 13, rip: 1 }), "general protection fault"),
            (ProcState::Ended(RunEnd::Fault { vector: 6, rip: 1 }), "invalid opcode"),
            (ProcState::Ended(RunEnd::Fault { vector: 0, rip: 1 }), "divide error"),
            (ProcState::Ended(RunEnd::Fault { vector: 3, rip: 1 }), "CPU exception"),
            (ProcState::Ended(RunEnd::BadFrame), "not its own"),
            (ProcState::Ended(RunEnd::CpuLost), "its CPU stopped answering"),
        ] {
            info.state = state;
            let reply = shell.ended(&info);
            let shown = text(&reply);
            assert!(shown.starts_with("\r\n[1]"), "{shown}");
            assert!(shown.contains(words), "{shown}");
            // The prompt and the half-typed line come back.
            assert!(shown.ends_with(&format!("{}ec", core::str::from_utf8(PROMPT).unwrap())), "{shown}");
        }
    }

    #[test]
    fn output_translates_newlines_and_marks_odd_or_dropped_bytes() {
        let shell = Shell::new();
        assert_eq!(text(&shell.output(b"a\x07\x1bb\n", false)), "a\u{fffd}\u{fffd}b\r\n");
        // A character may come in two writes.
        assert_eq!((shell.output(&"é".as_bytes()[..1], false).as_bytes(), shell.output(&"é".as_bytes()[1..], false).as_bytes()), (&[0xc3][..], &[0xa9][..]));
        assert_eq!(text(&shell.output(b"", true)), "(output was dropped)\r\n");
    }

    /// A volume of whole files in memory, for `install` and `run FILE.elf`.
    #[derive(Default)]
    struct Disk(Vec<(String, Vec<u8>)>, Option<Storage>);

    impl Disk {
        fn system(&mut self) -> Result<&mut Installed, &'static [u8]> {
            match self.1.as_mut().and_then(|storage| storage.system.as_mut()) {
                Some(Ok(system)) => Ok(system),
                Some(Err(why)) => Err(why),
                None => Err(b"not installed"),
            }
        }
    }

    impl Volume for Disk {
        fn install_system(&mut self) -> Result<u64, &'static [u8]> {
            let kib = self.format_spare()?;
            self.1.as_mut().unwrap().system = Some(Ok(Installed { active: Slot::A, previous: false, trial: false, gave_up: false }));
            Ok(kib)
        }
        fn update_system(&mut self) -> Result<Installed, &'static [u8]> {
            let system = self.system()?;
            *system = Installed { active: system.active.other(), previous: true, trial: true, gave_up: false };
            Ok(*system)
        }
        fn rollback_system(&mut self) -> Result<Installed, &'static [u8]> {
            let system = self.system()?;
            if !system.previous {
                return Err(b"no previous");
            }
            *system = Installed { active: system.active.other(), previous: false, trial: false, gave_up: true };
            Ok(*system)
        }
        fn trust_medium(&mut self) -> Result<Installed, &'static [u8]> {
            self.system().copied()
        }
        fn check_system(&mut self, each: &mut dyn FnMut(Slot, bool)) -> Result<(), &'static [u8]> {
            if self.1.is_none_or(|storage| storage.system.is_none()) {
                return Ok(());
            }
            let system = *self.system()?;
            each(system.active, true);
            if system.previous {
                each(system.active.other(), false);
            }
            Ok(())
        }
        fn list(&mut self, _: &str, _: &mut dyn FnMut(&str, bool, u64)) -> Result<(), &'static [u8]> {
            Ok(())
        }
        fn kind(&mut self, path: &str) -> Option<bool> {
            self.0.iter().find(|(p, _)| p == path).map(|(_, d)| d.is_empty() && !path.ends_with(".elf"))
        }
        fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, &'static [u8]> {
            let (_, data) = self.0.iter().find(|(p, _)| p == path).ok_or(&b"not_found"[..])?;
            let n = data.len().min(out.len());
            out[..n].copy_from_slice(&data[..n]);
            Ok(n)
        }
        fn write(&mut self, path: &str, data: &[u8]) -> Result<(), &'static [u8]> {
            self.0.retain(|(p, _)| p != path);
            self.0.push((path.into(), data.into()));
            Ok(())
        }
        fn make_folder(&mut self, path: &str) -> Result<(), &'static [u8]> {
            self.0.push((path.into(), Vec::new()));
            Ok(())
        }
        fn remove(&mut self, _: &str) -> Result<(), &'static [u8]> {
            Ok(())
        }
        fn rename(&mut self, _: &str, _: &str) -> Result<(), &'static [u8]> {
            Ok(())
        }
        fn copy(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]> {
            let data = self.0.iter().find(|(p, _)| p == from).ok_or(&b"not_found"[..])?.1.clone();
            self.write(to, &data)
        }
        fn check(&mut self, bad: &mut dyn FnMut(&str, &'static [u8])) -> Result<(u32, u64, u32), &'static [u8]> {
            let failed: Vec<_> = self.0.iter().filter(|(p, _)| p.starts_with("bad")).collect();
            failed.iter().for_each(|(p, _)| bad(p, b"corrupt"));
            Ok((self.0.len() as u32, self.0.iter().map(|(_, d)| d.len() as u64).sum(), failed.len() as u32))
        }
        fn storage(&mut self) -> Storage {
            self.1.unwrap_or_default()
        }
        fn format_spare(&mut self) -> Result<u64, &'static [u8]> {
            let storage = self.1.as_mut().ok_or(&b"no_disk"[..])?;
            let sectors = storage.spare_sectors.take().ok_or(&b"no_blank_disk"[..])?;
            *storage = Storage { persistent: true, kib: sectors / 2, progress: Progress::default(), spare_sectors: None, system: None };
            self.0.clear();
            Ok(sectors / 2)
        }
    }

    #[test]
    fn disk_check_names_what_is_damaged_and_counts_the_rest() {
        let mut shell = Shell::new();
        let mut check = |disk: &mut dyn Volume| {
            let reply = shell.input_with(b"disk check\r", facts, disk, &mut Fake::new());
            (reply.ran.unwrap(), text(&reply).to_owned())
        };
        let mut disk = Disk(vec![("a".into(), vec![1; 5]), ("bad/one".into(), vec![2; 7])], None);
        let (ran, shown) = check(&mut disk);
        assert_eq!(ran, "disk_check_damaged");
        assert!(shown.contains("damaged: bad/one (corrupt)\r\n2 files read, 12 bytes, 1 damaged\r\n"));
        disk.0.pop();
        assert_eq!(check(&mut disk).0, "disk_check");
        // However many, the sum is there.
        disk.0 = (0..128).map(|i| (format!("bad/{i:0>60}"), vec![0])).collect();
        let shown = check(&mut disk).1;
        assert_eq!(shown.matches("damaged: ").count(), 8);
        assert!(shown.contains("128 files read, 128 bytes, 128 damaged\r\n"), "{shown}");
        assert!(check(&mut NoVolume).1.contains("disk check: no_volume"));
    }

    #[test]
    fn disk_shows_where_files_live_and_formats_only_a_waiting_disk() {
        let mut shell = Shell::new();
        let mut procs = Fake::new();
        let mut cmd = |disk: &mut Disk, text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(b'\r');
            let reply = shell.input_with(&bytes, facts, disk, &mut procs);
            (reply.ran, String::from_utf8(reply.as_bytes().to_vec()).unwrap())
        };
        let mut none = Disk::default();
        let (ran, shown) = cmd(&mut none, "disk");
        assert_eq!(ran, Some("disk"));
        assert!(shown.contains("on the RAM disk (lost at power off), 0 KiB\r\nno persistent disk attached"), "{shown}");
        assert!(cmd(&mut none, "disk format").1.contains("disk format: no_disk"));
        let mut waiting = Disk(Vec::new(), Some(Storage { persistent: false, kib: 256, progress: Progress::default(), spare_sectors: Some(16384), system: None }));
        assert!(cmd(&mut waiting, "disk").1.contains("blank disk waiting: 8192 KiB; disk install puts WolfOS and\r\nyour files on it, disk format your files alone\r\n"));
        let (ran, shown) = cmd(&mut waiting, "disk format");
        assert_eq!(ran, Some("disk_format"));
        assert!(shown.contains("files now live on the persistent disk, 8192 KiB"), "{shown}");
        let shown = cmd(&mut waiting, "disk").1;
        assert!(shown.contains("on the persistent disk, 8192 KiB\r\n"), "{shown}");
        assert!(!shown.contains("no persistent disk"));
        assert!(cmd(&mut waiting, "disk format").1.contains("disk format: no_blank_disk"));
    }

    #[test]
    fn disk_installs_updates_rolls_back_and_checks_the_kernels() {
        let mut shell = Shell::new();
        let mut procs = Fake::new();
        let mut cmd = |disk: &mut Disk, text: &str| {
            let reply = shell.input_with(&[text.as_bytes(), b"\r"].concat(), facts, disk, &mut procs);
            (reply.ran.unwrap(), String::from_utf8(reply.as_bytes().to_vec()).unwrap())
        };
        let mut disk = Disk::default();
        for (text, ran) in [("disk install", "disk_install_refused"), ("disk update", "disk_update_refused"), ("disk rollback", "disk_rollback_refused"), ("disk trust", "disk_trust_refused")] {
            let (got, shown) = cmd(&mut disk, text);
            assert_eq!(got, ran);
            assert!(shown.contains(&format!("{text}: no")), "{shown}");
        }
        disk.1 = Some(Storage { persistent: false, kib: 256, progress: Progress::default(), spare_sectors: Some(16384), system: None });
        let (ran, shown) = cmd(&mut disk, "disk install");
        assert_eq!(ran, "disk_install");
        assert!(shown.contains("can start WolfOS from the disk now.\r\nYour files live there too, 8192 KiB"), "{shown}");
        assert!(cmd(&mut disk, "disk").1.contains("the disk starts WolfOS from slot a\r\n"));
        assert_eq!(cmd(&mut disk, "disk rollback").0, "disk_rollback_refused");
        let (ran, shown) = cmd(&mut disk, "disk update");
        assert_eq!(ran, "disk_update");
        assert!(shown.contains("updated. the disk starts WolfOS from slot b; the previous version\r\nis kept in slot a and in") && shown.contains("on trial until"), "{shown}");
        let (ran, shown) = cmd(&mut disk, "disk check");
        assert_eq!(ran, "disk_check_damaged");
        assert!(shown.contains("WolfOS in slot b: whole\r\nWolfOS in slot a: damaged\r\n"), "{shown}");
        let (ran, shown) = cmd(&mut disk, "disk rollback");
        assert_eq!(ran, "disk_rollback");
        assert!(shown.contains("rolled back. the disk starts WolfOS from slot a.\r\nthe one in slot b did not start"), "{shown}");
        assert_eq!(cmd(&mut disk, "disk trust").0, "disk_trust");
        disk.1.as_mut().unwrap().system = Some(Err(b"changed"));
        assert!(cmd(&mut disk, "disk").1.contains("WolfOS on it: changed\r\n"));
        assert!(cmd(&mut disk, "disk check").1.contains("WolfOS on it: changed\r\n"));
    }

    #[test]
    fn pkg_resolves_paths_and_passes_each_command_on() {
        let mut shell = Shell::new();
        let mut procs = Fake::new();
        let mut disk = Disk::default();
        disk.make_folder("system").unwrap();
        let mut cmd = |text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(b'\r');
            let reply = shell.input_with(&bytes, facts, &mut disk, &mut procs);
            // What the command printed, without the echoed line or the prompt.
            let all = String::from_utf8(reply.as_bytes().to_vec()).unwrap();
            let body = all.split_once("\r\n").map_or("", |(_, b)| b);
            (body.split("\x1b[1;32mwolf").next().unwrap().to_string(), reply.ran)
        };
        assert_eq!(cmd("pkg list"), ("List\r\n".into(), Some("pkg")));
        assert_eq!(cmd("pkg info /system/packages/plot.wpkg").0, "Info(\"system/packages/plot.wpkg\")\r\n");
        assert_eq!(cmd("cd system").0, "");
        assert_eq!(cmd("pkg install packages/plot.wpkg").0, "Install { path: \"system/packages/plot.wpkg\", unverified: false }\r\n");
        assert_eq!(cmd("pkg install ../a.wpkg --unverified").0, "Install { path: \"a.wpkg\", unverified: true }\r\n");
        assert_eq!(cmd("pkg remove plot").0, "Remove(\"plot\")\r\n");
        assert_eq!(cmd("pkg remove busy").0, "pkg: not installed\r\n");
        let usage = "pkg list | info FILE | install FILE [--unverified] | remove NAME\r\npkg publishers | trust FILE | distrust NAME\r\n";
        assert_eq!(cmd("pkg trust ../ada.key").0, "Trust(\"ada.key\")\r\n");
        assert_eq!(cmd("pkg distrust ada").0, "Distrust(\"ada\")\r\n");
        assert_eq!(cmd("pkg publishers").0, "Publishers\r\n");
        for wrong in ["pkg", "pkg list x", "pkg install", "pkg install a.wpkg --force", "pkg remove", "pkg erase x"] {
            assert_eq!(cmd(wrong), (usage.into(), Some("pkg")), "{wrong}");
        }
        assert_eq!(cmd("pkgs").1, Some("unknown"));
        // Without a package manager the shell says so.
        let mut none = NoProcesses;
        let reply = shell.input_with(b"pkg list\r", facts, &mut disk, &mut none);
        let shown = String::from_utf8(reply.as_bytes().to_vec()).unwrap();
        assert!(shown.contains("\r\npkg: no package manager on this desktop\r\n"), "{shown}");
    }

    #[test]
    fn install_puts_a_program_in_apps_and_run_loads_elf_files() {
        let mut shell = Shell::new();
        shell.set_programs(&[("hello", "greets"), ("spin", "loops")]);
        let mut procs = Fake::new();
        let mut disk = Disk::default();
        let cmd = |shell: &mut Shell, procs: &mut Fake, disk: &mut Disk, text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(b'\r');
            let reply = shell.input_with(&bytes, facts, disk, procs);
            String::from_utf8(reply.as_bytes().to_vec()).unwrap()
        };
        let shown = cmd(&mut shell, &mut procs, &mut disk, "install hello");
        assert!(shown.contains("installed /apps/hello.elf, 10 bytes\r\n"), "{shown}");
        assert_eq!(disk.0.iter().filter(|(p, _)| p == "apps").count(), 1);
        // Installing again keeps the one folder and replaces the file.
        cmd(&mut shell, &mut procs, &mut disk, "install hello");
        assert_eq!(disk.0.iter().filter(|(p, _)| p == "apps").count(), 1);
        assert!(cmd(&mut shell, &mut procs, &mut disk, "install spin").contains("no program named spin"));
        assert!(cmd(&mut shell, &mut procs, &mut disk, "install nope").contains("no program named nope"));
        // A copy under another name runs under that name, from any folder.
        disk.copy("apps/hello.elf", "greet.elf").unwrap();
        let shown = cmd(&mut shell, &mut procs, &mut disk, "run greet.elf &");
        assert!(shown.contains("[1] greet started\r\n"), "{shown}");
        assert_eq!(procs.list[0].name.as_str(), "greet");
        let shown = cmd(&mut shell, &mut procs, &mut disk, "run /apps/hello.elf &");
        assert!(shown.contains("[2] hello started"), "{shown}");
        // A path with spaces runs when quoted.
        disk.copy("apps/hello.elf", "my app.elf").unwrap();
        let shown = cmd(&mut shell, &mut procs, &mut disk, "run \"my app.elf\" &");
        assert!(shown.contains("[3] my app started"), "{shown}");
        assert!(cmd(&mut shell, &mut procs, &mut disk, "run my app.elf").contains("no program named my;"));
        // Words after the program are its arguments, quotes keeping
        // spaces; each reaches the process with a NUL after it.
        cmd(&mut shell, &mut procs, &mut disk, "run greet.elf docs/a.txt \"two words\" &");
        assert_eq!(procs.args.last().unwrap(), b"docs/a.txt\0two words\0");
        assert_eq!(procs.args[0], b"");
        // Missing or non-ELF files are refused, and nothing starts.
        disk.write("notes.elf", b"just text").unwrap();
        assert!(cmd(&mut shell, &mut procs, &mut disk, "run notes.elf").contains("run: not an ELF file"));
        assert!(cmd(&mut shell, &mut procs, &mut disk, "run missing.elf").contains("run: cannot read the file"));
        assert_eq!(procs.list.len(), 4);
        // Foreground from a file waits like a program does.
        let reply = shell.input_with(b"run greet.elf\r", facts, &mut disk, &mut procs);
        assert_eq!(reply.action, Action::Wait);
    }

    #[test]
    fn process_names_are_cut_at_a_character_boundary() {
        assert_eq!(ProcName::new("hello").as_str(), "hello");
        assert_eq!(ProcName::new("a-very-long-program-name").as_str(), "a-very-long-prog");
        assert_eq!(ProcName::new("çççççççççç").as_str(), "çççççççç");
        assert_eq!(ProcName::new("").as_str(), "");
    }
}
