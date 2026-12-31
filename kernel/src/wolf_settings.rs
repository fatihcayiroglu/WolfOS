//! WolfSettings (ADR-0332): the desktop's settings application. A short
//! list of settings, chosen with Up and Down and changed with Left, Right,
//! Enter or Space; the desktop applies each change at once and keeps the
//! values in a file, `FILE`, on its WolfFS volume. Pure: it keeps the
//! selection and turns keys into changes, the screen into text, and the
//! values into the file's text and back.

use wolfos_model::audio_service::Controls;
use wolfos_model::device_profile::{Decision, Profile};
use wolfos_model::comfort::{Alert, Edges, Filter, PAUSES};
use wolfos_model::ease::{Ease, POINTERS};
use wolfos_model::lens::ZOOMS;
use wolfos_model::screen_keys::Show;
use wolfos_model::net_policy::Access;
use wolfos_model::speech::{Language, RATES};
use wolfos_model::key_layouts::KeyLayout;
use wolfos_model::desk_words as words;
use wolfos_model::civil_time::{parse_zone, zone_text};
use wolfos_model::screen_modes::{self, Info, SCREENS};
use wolfos_model::screen_setup::Setup;
use wolfos_model::file_seal::Kind;
use wolfos_model::theme::Accent;
use wolfos_model::icons::Icon;
use wolfos_model::marks::{self, Mark};

/// HID usages the settings read.
const RIGHT: u16 = 0x4f;
const LEFT: u16 = 0x50;
const DOWN: u16 = 0x51;
const UP: u16 = 0x52;
const ENTER: u16 = 0x28;
const SPACE: u16 = 0x2c;
const HOME: u16 = 0x4a;
const PAGE_UP: u16 = 0x4b;
const END: u16 = 0x4d;
const PAGE_DOWN: u16 = 0x4e;

/// Settings the window shows at once; it goes along with the chosen one.
pub const SHOWN: usize = 20;

/// Pointer speeds the desktop offers: motion is multiplied by this.
pub const SPEEDS: [u8; 3] = [1, 2, 3];

/// The settings, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Layout,
    /// The language the desktop and its programs write (ADR-0533).
    Words,
    Speed,
    Volume,
    Mute,
    Scale,
    /// The size of the screen the desktop started on (ADR-0436).
    Screen,
    /// The second screen: its size, or off.
    Second,
    /// The layout Left GUI+Space changes to and back.
    Other,
    SecondScale,
    /// How a screen stands turned (ADR-0455).
    Turn(usize),
    /// Where the second screen is, or that it shows the same.
    Place,
    /// The screen with the bars.
    Primary,
    /// Whether each screen shows a desktop of its own (ADR-0497).
    Apart,
    /// Whether windows are open again as they were left (ADR-0498).
    Keep,
    /// Whether notices are kept without being shown (ADR-0499).
    Quiet,
    /// How large text windows write.
    Letters,
    /// Dark or light (ADR-0496).
    Colours,
    /// The colour of what is on, and whether shadows are drawn (ADR-0620).
    Accent,
    Effects,
    /// High contrast, sticky keys, the pointer's size (ADR-0458).
    Contrast,
    Sticky,
    Pointer,
    /// Keys that are held or don't count twice, the pointer's colour, the
    /// screens' colours, and what tells of a notice (ADR-0500).
    Slow,
    Bounce,
    Ink,
    Filter,
    Alert,
    /// How letters are smoothed (ADR-0503).
    Edges,
    /// Whether windows are seen to go where they go (ADR-0501).
    Motion,
    /// The magnifier, the screen reader, the number pad for the pointer
    /// (ADR-0460).
    Magnifier,
    Look,
    Reader,
    /// The reader's voice: its language, speed and volume.
    Voice,
    Rate,
    Loud,
    Keys,
    /// The keyboard on the screen (ADR-0512).
    Board,
    /// The network: used or not, and what each program that uses it may do
    /// without asking (ADR-0464).
    Network,
    App(usize),
    /// How many firewall rules there are; they are made in WolfTerminal.
    Rules,
    /// Bluetooth's devices; WolfMonitor has the page about them (ADR-0554).
    Radio,
    /// What kind of machine it is, or that the firmware says (ADR-0469).
    Device,
    /// How bright its own screen is (ADR-0510).
    Bright,
    /// How it treats power, and what its lid does (ADR-0487).
    Power,
    Lid,
    /// What the passphrase guards (ADR-0524, ADR-0534): whether there is one,
    /// a recovery key, a part in the TPM, sealed files, and whether the
    /// desktop locks itself. WolfTerminal's `vault` says more.
    Vault(Guard),
}

/// The rows about the passphrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guard {
    Passphrase,
    Recovery,
    Chip,
    Files,
    Locks,
}

/// The programs that use the network.
pub const NET_APPS: [&str; 4] = ["fetch", "get", "ask", "serve"];

/// What the rows about the network show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Net {
    pub off: bool,
    pub state: NetNow,
    pub apps: [Access; NET_APPS.len()],
    pub rules: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetNow {
    #[default]
    NoDevice,
    NoLink,
    NoAddress,
    Connected,
}

const ROWS: [Row; 55] = [
    Row::Layout, Row::Speed, Row::Volume, Row::Mute, Row::Scale, Row::Screen, Row::Second, Row::Other,
    Row::SecondScale, Row::Turn(0), Row::Turn(1), Row::Place, Row::Primary, Row::Apart, Row::Keep, Row::Quiet, Row::Words, Row::Letters, Row::Edges,
    Row::Colours, Row::Accent, Row::Effects, Row::Contrast, Row::Filter, Row::Sticky, Row::Slow, Row::Bounce, Row::Pointer, Row::Ink, Row::Motion, Row::Alert, Row::Magnifier, Row::Look,
    Row::Reader, Row::Voice, Row::Rate, Row::Loud, Row::Keys, Row::Board,
    Row::Network, Row::App(0), Row::App(1), Row::App(2), Row::App(3), Row::Rules, Row::Radio,
    Row::Device, Row::Bright, Row::Power, Row::Lid,
    Row::Vault(Guard::Passphrase), Row::Vault(Guard::Recovery), Row::Vault(Guard::Chip), Row::Vault(Guard::Files), Row::Vault(Guard::Locks),
];

/// The settings that are also in the panel with the notices (ADR-0499).
pub const QUICK: [Row; 8] = [Row::Volume, Row::Mute, Row::Network, Row::Layout, Row::Colours, Row::Contrast, Row::Reader, Row::Quiet];

/// The pause `step` places after `ms`.
fn pause(ms: u16, step: isize) -> u16 {
    let at = PAUSES.iter().position(|&own| own == ms).unwrap_or(0) as isize;
    PAUSES[(at + step).rem_euclid(PAUSES.len() as isize) as usize]
}

/// How many rows are above this one.
#[cfg(test)]
pub fn above(row: Row) -> usize {
    ROWS.iter().position(|&own| own == row).unwrap()
}

/// What a key asks the desktop to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing: an unknown key or a release.
    None,
    /// The selection moved; only the screen changes.
    Selection,
    /// Switch to the next keyboard layout (+1) or the one before (-1).
    Layout(i8),
    /// The same for the other layout.
    Other(i8),
    /// Write the next language.
    Words(i8),
    /// Use this pointer speed.
    Speed(u8),
    Volume(u8),
    Mute(bool),
    /// The next larger interface scale a screen has room for (+1) or the
    /// one before (-1).
    Scale(usize, i8),
    Turn(usize, i8),
    Place(i8),
    Primary,
    /// Each screen its own desktops, or all the same.
    Apart,
    Keep,
    Quiet,
    /// Switch the network on or off.
    Network,
    /// Another access for one of `NET_APPS`.
    App(usize, i8),
    Letters(i8),
    /// The next kind of machine (+1) or the one before (-1).
    Device(i8),
    Power(i8),
    Lid(i8),
    /// Brighter (+1) or darker (-1).
    Bright(i8),
    Ease(Ease),
    /// Go to the page of Bluetooth's devices.
    Radio,
    /// The next size this screen offers (+1) or the one before (-1).
    Screen(usize, i8),
    /// Something about the passphrase; most of it asks for that.
    Vault(Guard),
}

/// The file the desktop keeps its settings in, at the volume's root.
pub const FILE: &str = "settings.conf";
/// The most bytes that file holds when written here.
pub const FILE_BYTES: usize = 1024;

/// Settings read back from `FILE`: each one only if its line was there
/// and its value one the desktop offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    pub layout: Option<KeyLayout>,
    pub other: Option<KeyLayout>,
    pub speed: Option<u8>,
    pub volume: Option<u8>,
    pub muted: Option<bool>,
    /// The plain setup but for what the file says, if it says anything of it.
    pub setup: Option<Setup>,
    /// Minutes east of UTC.
    pub zone: Option<i16>,
    pub screens: Screens,
}

/// The size chosen for each screen, if one was; None inside for a second
/// screen switched off.
pub type Screens = [Option<Option<(u32, u32)>>; SCREENS];

/// The file's text for these values, a line each; a setup, a time zone,
/// screen sizes and another layout than US only if one was chosen.
pub fn store((layout, other): (KeyLayout, KeyLayout), speed: u8, audio: Controls, setup: Setup, zone: i16, screens: Screens, out: &mut [u8; FILE_BYTES]) -> usize {
    let mut n = 0;
    let mut put = |part: &[u8]| {
        out[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    };
    let volume = digits(audio.volume().into());
    let east = zone_text(zone);
    let place: [&[u8]; 3] = if zone == 0 { [b""; 3] } else { [b"zone=", &east, b"\n"] };
    for part in [
        &b"layout="[..],
        layout.code().as_bytes(),

        b"\nspeed=",
        &[b'0' + speed % 10],
        b"\nvolume=",
        &volume[..],
        b"\nmuted=",
        if audio.muted() { b"1" } else { b"0" },
        b"\n",
    ] {
        put(part);
    }
    setup.store(&mut put);
    for part in [
        place[0],
        place[1],
        place[2],
        &b"other="[..if other == KeyLayout::Us { 0 } else { 6 }],
        if other == KeyLayout::Us { b"" } else { other.code().as_bytes() },
        if other == KeyLayout::Us { b"" } else { b"\n" },
    ] {
        put(part);
    }
    for (chosen, name) in screens.into_iter().zip([&b"screen="[..], b"screen2="]) {
        let Some(size) = chosen else { continue };
        let mut text = [0u8; 11];
        for part in [name, size.map_or(b"off", |size| screen_modes::text(size, &mut text)), b"\n"] {
            put(part);
        }
    }
    n
}

/// A share in percent, or that it is chosen by itself.
fn share(value: u16, out: &mut impl FnMut(&[u8])) {
    if value == 0 {
        return out(b"Auto");
    }
    out(&digits(value)[usize::from(value < 100)..]);
    out(b"%");
}

fn digits(value: u16) -> [u8; 3] {
    [100, 10, 1].map(|place| b'0' + (value / place % 10) as u8)
}

fn percent(value: &[u8]) -> Option<u16> {
    if value.is_empty() || value.len() > 3 || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(value.iter().fold(0u16, |n, b| n * 10 + u16::from(b - b'0')))
}

/// Read the file's text: unknown lines, unknown values and anything that
/// is not `name=value` are skipped, so a damaged file changes nothing.
pub fn load(text: &[u8]) -> Stored {
    let mut stored = Stored::default();
    for line in text.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(at) = line.iter().position(|&b| b == b'=') else { continue };
        let (name, value) = (line[..at].trim_ascii(), line[at + 1..].trim_ascii());
        match (name, value) {
            (b"layout", _) => stored.layout = KeyLayout::find(value).or(stored.layout),
            (b"other", _) => stored.other = KeyLayout::find(value).or(stored.other),
            (b"speed", [digit]) if SPEEDS.contains(&digit.wrapping_sub(b'0')) => {
                stored.speed = Some(digit - b'0');
            }
            (b"volume", _) => { if let Some(v) = percent(value).filter(|&v| v <= 100) { stored.volume = Some(v as u8); } }
            (b"zone", _) => { if let Some(v) = parse_zone(value) { stored.zone = Some(v); } }
            (b"screen2", b"off") => stored.screens[1] = Some(None),
            (b"screen", _) => { if let Some(size) = screen_modes::parse(value) { stored.screens[0] = Some(Some(size)); } }
            (b"screen2", _) => { if let Some(size) = screen_modes::parse(value) { stored.screens[1] = Some(Some(size)); } }
            (b"muted", b"0") => stored.muted = Some(false),
            (b"muted", b"1") => stored.muted = Some(true),
            _ => {
                let mut setup = stored.setup.unwrap_or_default();
                if setup.load(name, value) {
                    stored.setup = Some(setup);
                }
            }
        }
    }
    stored
}

/// The window's last row: where the values are kept, or that they could
/// not be written. `network`: it was what the user decided about it.
/// `waits`: the disk is still writing it (ADR-0482).
pub const fn stored_note(written: Option<bool>, network: bool, waits: bool) -> &'static [u8] {
    match written {
        Some(true) if waits => b" Saving: not on the disk yet.",
        Some(true) if network => b" Saved to WolfFS: network.conf",
        None => b" Kept in WolfFS: settings.conf",
        Some(true) => b" Saved to WolfFS: settings.conf",
        Some(false) => b" Not saved: WolfFS refused it",
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    row: usize,
    /// The first one shown.
    first: usize,
    /// Whether there is a sound device.
    pub sound: bool,
    /// The network when the window was drawn.
    pub net: Net,
    /// Bluetooth's devices: how many are in use, of how many that are paired.
    /// None without an adapter.
    pub radio: Option<(u8, u8)>,
    /// The kind of machine the firmware describes.
    pub device: Decision,
    /// How bright the machine's own screen is, where that can be set.
    pub panel: Option<u8>,
    /// How the person's files are, and whether there is a TPM.
    pub files: Kind,
    pub tpm: bool,
}

impl Settings {
    pub const fn new() -> Self {
        Self { row: 0, first: 0, sound: false, net: Net { off: false, state: NetNow::NoDevice, apps: [Access::Ask; NET_APPS.len()], rules: 0 }, radio: None, device: Decision { profile: Profile::Unknown, source: wolfos_model::device_profile::Source::Fallback }, panel: None, files: Kind::Open, tpm: false }
    }

    pub const fn selected(&self) -> Row {
        ROWS[self.row]
    }

    /// A key press, given the values in use. Releases change nothing.
    pub fn key(&mut self, usage: u16, down: bool, speed: u8, audio: Controls, ease: Ease) -> Change {
        if !down {
            return Change::None;
        }
        let row = match usage {
            UP => Some(self.row.saturating_sub(1)),
            DOWN => Some(self.row + 1),
            PAGE_UP => Some(self.row.saturating_sub(SHOWN)),
            PAGE_DOWN => Some(self.row + SHOWN),
            HOME => Some(0),
            END => Some(ROWS.len()),
            _ => None,
        };
        if let Some(row) = row {
            self.row = row.min(ROWS.len() - 1);
            self.first = self.first.clamp((self.row + 1).saturating_sub(SHOWN), self.row);
            return Change::Selection;
        }
        let step: isize = match usage {
            LEFT => -1,
            RIGHT | ENTER | SPACE => 1,
            _ => return Change::None,
        };
        match self.selected() {
            Row::Layout => Change::Layout(step as i8),
            Row::Words => Change::Words(step as i8),
            Row::Other => Change::Other(step as i8),
            Row::Speed => {
                let at = SPEEDS.iter().position(|&s| s == speed).unwrap_or(0) as isize;
                let next = (at + step).rem_euclid(SPEEDS.len() as isize) as usize;
                Change::Speed(SPEEDS[next])
            }
            Row::Volume => Change::Volume((isize::from(audio.volume()) + step * 5).clamp(0, 100) as u8),
            Row::Mute => Change::Mute(!audio.muted()),
            Row::Scale => Change::Scale(0, step as i8),
            Row::SecondScale => Change::Scale(1, step as i8),
            Row::Turn(screen) => Change::Turn(screen, step as i8),
            Row::Place => Change::Place(step as i8),
            Row::Primary => Change::Primary,
            Row::Apart => Change::Apart,
            Row::Keep => Change::Keep,
            Row::Quiet => Change::Quiet,
            Row::Network => Change::Network,
            Row::App(app) => Change::App(app, step as i8),
            Row::Rules => Change::None,
            Row::Radio => Change::Radio,
            Row::Letters => Change::Letters(step as i8),
            Row::Device => Change::Device(step as i8),
            Row::Colours => Change::Ease(Ease { light: !ease.light, ..ease }),
            Row::Accent => Change::Ease(Ease { accent: ease.accent.step(step as i8), ..ease }),
            Row::Effects => Change::Ease(Ease { plain: !ease.plain, ..ease }),
            Row::Power => Change::Power(step as i8),
            Row::Lid => Change::Lid(step as i8),
            Row::Vault(guard) => Change::Vault(guard),
            Row::Bright => Change::Bright(step as i8),
            Row::Contrast => Change::Ease(Ease { contrast: !ease.contrast, ..ease }),
            Row::Sticky => Change::Ease(Ease { sticky: !ease.sticky, ..ease }),
            Row::Slow => Change::Ease(Ease { slow: pause(ease.slow, step), ..ease }),
            Row::Bounce => Change::Ease(Ease { bounce: pause(ease.bounce, step), ..ease }),
            Row::Ink => Change::Ease(Ease { ink: ease.ink.step(step as i8), ..ease }),
            Row::Filter => Change::Ease(Ease { filter: ease.filter.step(step as i8), ..ease }),
            Row::Motion => Change::Ease(Ease { calm: !ease.calm, ..ease }),
            Row::Edges => Change::Ease(Ease { edges: ease.edges.step(step as i8), ..ease }),
            Row::Alert => Change::Ease(Ease { alert: ease.alert.step(step as i8), ..ease }),
            Row::Reader => Change::Ease(Ease { reader: !ease.reader, ..ease }),
            Row::Board => Change::Ease(Ease { board: ease.board.next(step as i8), ..ease }),
            Row::Keys => Change::Ease(Ease { keys: !ease.keys, ..ease }),
            Row::Magnifier => {
                let at = ZOOMS.iter().position(|&size| size == ease.zoom).unwrap_or(0) as isize;
                Change::Ease(Ease { zoom: ZOOMS[(at + step).rem_euclid(ZOOMS.len() as isize) as usize], ..ease })
            }
            Row::Look => Change::Ease(Ease { look: ease.look.step(step as i8), ..ease }),
            Row::Voice => {
                let next = (ease.language as isize + step).rem_euclid(Language::ALL.len() as isize);
                Change::Ease(Ease { language: Language::ALL[next as usize], ..ease })
            }
            Row::Rate => {
                let at = RATES.iter().position(|&rate| rate == ease.rate).unwrap_or(2) as isize;
                Change::Ease(Ease { rate: RATES[(at + step).clamp(0, RATES.len() as isize - 1) as usize], ..ease })
            }
            Row::Loud => Change::Ease(Ease { loud: (isize::from(ease.loud) + step * 10).clamp(0, 100) as u8, ..ease }),
            Row::Pointer => {
                let at = POINTERS.iter().position(|&size| size == ease.pointer).unwrap_or(0) as isize;
                Change::Ease(Ease { pointer: POINTERS[(at + step).rem_euclid(POINTERS.len() as isize) as usize], ..ease })
            }
            Row::Screen => Change::Screen(0, step as i8),
            Row::Second => Change::Screen(1, step as i8),
        }
    }

    /// A press on the window's row `row`: chooses what is there, and on what
    /// is chosen already gives the key that changes it, with `back` the other
    /// way. The rows that say how many more there are go on to those.
    pub fn click(&mut self, row: i32, back: bool) -> Option<u16> {
        const LAST: usize = 2 + SHOWN;
        match usize::try_from(row) {
            Ok(1) if self.first > 0 => Some(PAGE_UP),
            Ok(LAST) if self.first + SHOWN < ROWS.len() => Some(PAGE_DOWN),
            Ok(row @ 2..LAST) => {
                let chosen = self.first + row - 2;
                if chosen == self.row {
                    return Some(if back { LEFT } else { RIGHT });
                }
                self.row = chosen;
                None
            }
            _ => None,
        }
    }

    /// The window's text for the current values, as terminal output.
    pub fn text(&self, (layout, other): (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        let out = &mut |text: &[u8]| words::say(text, setup.words, out);
        let after = ROWS.len() - self.first - SHOWN;
        let more = |arrow: &str, count: usize, out: &mut dyn FnMut(&[u8])| {
            if count > 0 {
                out(b"   ");
                out(arrow.as_bytes());
                out(b" ");
                let count = digits(count as u16);
                out(&count[count.iter().take(2).take_while(|&&b| b == b'0').count()..]);
                out(b" more");
            }
            out(b"\r\n");
        };
        out(b"\x1b[?25l\x1b[H\x1b[2J \x1b[1mWolfSettings\x1b[m\r\n");
        more("↑", self.first, out);
        self.rows(self.first..self.first + SHOWN, (layout, other), speed, audio, setup, screens, out);
        more("↓", after, out);
        out(b" Refresh rate: the screen's own\r\n");
        out(b" Audio: ");
        out(if self.sound { b"WolfAudio" } else { b"no admitted device" });
        out(b"\r\n Mic consent: WolfTerminal mic command");
        out(b"\r\n");
        out(b" Up/Down choose, Left/Right change");
    }

    /// All of them, for whoever hears them.
    pub fn all(&self, names: (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        self.rows(0..ROWS.len(), names, speed, audio, setup, screens, out);
    }

    /// The setting in row `n` of the text, if there is one.
    pub fn seen(&self, n: usize) -> Option<Row> {
        let n = n.checked_sub(2).filter(|&n| n < SHOWN)?;
        ROWS.get(self.first + n).copied()
    }

    /// What a setting is drawn with besides its text (ADR-0620): a sign for
    /// what it is about, and a switch or a slider for its value.
    pub fn shown(&self, row: Row, audio: Controls, setup: Setup) -> marks::Row {
        let ease = setup.ease;
        let sign = match row {
            Row::Words | Row::Layout | Row::Other | Row::Sticky | Row::Slow | Row::Bounce | Row::Board | Row::Keys => Icon::Keyboard,
            Row::Volume | Row::Voice | Row::Rate | Row::Loud | Row::Reader => Icon::Sound,
            Row::Mute => Icon::Silent,
            Row::Scale | Row::SecondScale | Row::Turn(_) | Row::Place | Row::Primary | Row::Screen | Row::Second | Row::Bright => Icon::Screen,
            Row::Quiet | Row::Alert => Icon::Bell,
            Row::Letters | Row::Edges => Icon::Text,
            Row::Colours | Row::Accent | Row::Effects | Row::Contrast | Row::Filter | Row::Ink => Icon::Colours,
            Row::Network | Row::App(_) | Row::Rules | Row::Radio => Icon::Network,
            Row::Vault(_) => Icon::Shield,
            Row::Magnifier | Row::Look => Icon::Search,
            Row::Power | Row::Lid => Icon::Power,
            Row::Apart | Row::Keep => Icon::Program,
            Row::Device => Icon::Monitor,
            Row::Speed | Row::Pointer | Row::Motion => Icon::Settings,
        };
        let mark = match row {
            Row::Volume => Mark::Slider(audio.volume()),
            Row::Loud => Mark::Slider(ease.loud),
            Row::Bright => self.panel.map_or(Mark::None, Mark::Slider),
            Row::Accent => Mark::Accents(ease.accent),
            Row::Mute => Mark::Switch(audio.muted()),
            Row::Quiet => Mark::Switch(setup.quiet),
            Row::Keep => Mark::Switch(setup.keep),
            Row::Contrast => Mark::Switch(ease.contrast),
            Row::Sticky => Mark::Switch(ease.sticky),
            Row::Effects => Mark::Switch(!ease.plain),
            Row::Motion => Mark::Switch(!ease.calm),
            Row::Reader => Mark::Switch(ease.reader),
            Row::Keys => Mark::Switch(ease.keys),
            Row::Network if self.net.state != NetNow::NoDevice => Mark::Switch(!self.net.off),
            _ => Mark::None,
        };
        marks::Row { sign: Some(sign), mark, bright: false }
    }

    fn rows(&self, which: core::ops::Range<usize>, names: (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        for (index, row) in ROWS.iter().enumerate().take(which.end).skip(which.start) {
            self.row(row, index == self.row, names, speed, audio, setup, screens, out);
        }
    }

    /// The panel's line for quick setting `n`, and what a key does to it.
    pub fn quick(&self, n: usize, chosen: bool, names: (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        self.row(&QUICK[n], chosen, names, speed, audio, setup, screens, out);
    }

    pub fn quick_key(&self, n: usize, usage: u16, speed: u8, audio: Controls, ease: Ease) -> Change {
        let row = ROWS.iter().position(|&row| row == QUICK[n]).unwrap_or(0);
        Self { row, ..*self }.key(usage, true, speed, audio, ease)
    }

    fn row(&self, row: &Row, chosen: bool, (layout, other): (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        out(if chosen { b" \x1b[7m> " } else { b"   " });
        let out = &mut |text: &[u8]| words::say(text, setup.words, out);
        match row {
            Row::Words => {
                out(b"Language         ");
                out(setup.words.name().as_bytes());
            }
            Row::Layout => {
                out(b"Keyboard layout  ");
                out(layout);
            }
            Row::Other => {
                out(b"GUI+Space layout ");
                out(other);
            }
            Row::Speed => {
                out(b"Pointer speed    ");
                out(&[b'0' + speed, b'x']);
            }
            Row::Volume => {
                out(b"Output volume    ");
                let value = digits(audio.volume().into());
                let start = if audio.volume() < 10 { 2 } else if audio.volume() < 100 { 1 } else { 0 };
                out(&value[start..]);
                out(b"%");
            }
            Row::Mute => {
                out(b"Output mute      ");
                out(if audio.muted() { b"On" } else { b"Off" });
            }
            Row::Scale | Row::SecondScale => {
                let second = usize::from(*row == Row::SecondScale);
                out([&b"Interface scale  "[..], b"Second scale     "][second]);
                share(setup.scales[second], out);
            }
            Row::Turn(screen) => {
                out([&b"Screen turned    "[..], b"Second turned    "][*screen]);
                out(setup.turns[*screen].name().as_bytes());
                out(b" degrees");
            }
            Row::Place => {
                out(b"Second's place   ");
                out(setup.place.name().as_bytes());
            }
            Row::Primary => {
                out(b"Bars and menu on screen ");
                out(&[b'1' + setup.primary]);
            }
            Row::Apart => {
                out(b"Desktops         ");
                out(if setup.apart { b"Each screen's" } else { b"All screens" });
            }
            Row::Keep => {
                out(b"Windows at start ");
                out(if setup.keep { b"As left" } else { b"As ever" });
            }
            Row::Quiet => {
                out(b"Do not disturb   ");
                out(if setup.quiet { b"On" } else { b"Off" });
            }
            Row::Letters => {
                out(b"Text size        ");
                share(setup.letters, out);
            }
            Row::Colours => {
                out(b"Colours          ");
                out(if setup.ease.light { b"Light" } else { b"Dark" });
            }
            Row::Accent => {
                out(b"Accent colour    ");
                out(match setup.ease.accent {
                    Accent::Amber => b"Amber",
                    Accent::Frost => b"Frost",
                    Accent::Pine => b"Pine",
                    Accent::Dusk => b"Dusk",
                    Accent::Berry => b"Berry",
                    Accent::Stone => b"Stone",
                });
            }
            Row::Effects => {
                out(b"Effects          ");
                out(if setup.ease.plain { b"None, for speed" } else { b"Shadows and glass" });
            }
            Row::Contrast => {
                out(b"High contrast    ");
                out(if setup.ease.contrast { b"On" } else { b"Off" });
            }
            Row::Sticky => {
                out(b"Sticky keys      ");
                out(if setup.ease.sticky { b"On" } else { b"Off" });
            }
            Row::Pointer => {
                out(b"Pointer size     ");
                share(setup.ease.pointer, out);
            }
            Row::Slow | Row::Bounce => {
                let (name, ms) = if *row == Row::Slow { (&b"Slow keys        "[..], setup.ease.slow) } else { (&b"Bounce keys      "[..], setup.ease.bounce) };
                out(name);
                if ms == 0 {
                    out(b"Off");
                } else {
                    out(&digits(ms));
                    out(b" ms");
                }
            }
            Row::Ink => {
                out(b"Pointer colour   ");
                out(setup.ease.ink.name().as_bytes());
            }
            Row::Filter => {
                out(b"Colour filter    ");
                out(match setup.ease.filter {
                    Filter::Plain => b"Off",
                    Filter::Red => b"For red-blind eyes",
                    Filter::Green => b"For green-blind eyes",
                    Filter::Blue => b"For blue-blind eyes",
                    Filter::Grey => b"Greys only",
                });
            }
            Row::Motion => {
                out(b"Motion           ");
                out(if setup.ease.calm { b"Off" } else { b"On" });
            }
            Row::Edges => {
                out(b"Letter edges     ");
                out(match setup.ease.edges {
                    Edges::Grey => b"Whole pixels",
                    Edges::Rgb => b"Stripes, red first",
                    Edges::Bgr => b"Stripes, blue first",
                });
            }
            Row::Alert => {
                out(b"Notices also     ");
                out(match setup.ease.alert {
                    Alert::Line => b"Nothing",
                    Alert::Flash => b"Light up the edge",
                    Alert::Sound => b"Make a sound",
                    Alert::Both => b"Light up and sound",
                });
            }
            Row::Magnifier => {
                out(b"Magnifier        ");
                if setup.ease.zoom == ZOOMS[0] { out(b"Off") } else { share(setup.ease.zoom, out) }
            }
            Row::Look => {
                out(b"Magnifier shape  ");
                out(setup.ease.look.name().as_bytes());
            }
            Row::Voice => {
                out(b"Reader voice     ");
                out(setup.ease.language.name().as_bytes());
            }
            Row::Rate => {
                out(b"Voice speed      ");
                share(setup.ease.rate, out);
            }
            Row::Loud => {
                out(b"Voice volume     ");
                let loud = u16::from(setup.ease.loud);
                out(&digits(loud)[usize::from(loud < 100) + usize::from(loud < 10)..]);
                out(b"%");
            }
            Row::Reader => {
                out(b"Screen reader    ");
                out(if setup.ease.reader { b"On" } else { b"Off" });
            }
            Row::Keys => {
                out(b"Mouse keys       ");
                out(if setup.ease.keys { b"On" } else { b"Off" });
            }
            Row::Board => {
                out(b"Screen keyboard  ");
                out(match setup.ease.board {
                    Show::Auto => b"By touch",
                    Show::On => b"On",
                    Show::Off => b"Off",
                });
            }
            Row::Network => {
                out(b"Network          ");
                out(match (self.net.off, self.net.state) {
                    (true, _) => b"Off",
                    (_, NetNow::NoDevice) => b"On (no device)",
                    (_, NetNow::NoLink) => b"On (no cable)",
                    (_, NetNow::NoAddress) => b"On (no address)",
                    (_, NetNow::Connected) => b"On (connected)",
                });
            }
            Row::App(app) => {
                out(b"  ");
                out(NET_APPS[*app].as_bytes());
                out(&b"               "[NET_APPS[*app].len()..]);
                out(match self.net.apps[*app] {
                    Access::Ask => b"Asks",
                    Access::Allow => b"Allowed",
                    Access::Serve => b"Serves network",
                    Access::ServeAll => b"Serves everybody",
                    Access::Block => b"Blocked",
                });
            }
            Row::Rules => {
                out(b"Firewall rules   ");
                let rules = self.net.rules as u16;
                out(&digits(rules)[usize::from(rules < 10) + 1..]);
            }
            Row::Radio => {
                out(b"Bluetooth        ");
                match self.radio {
                    None => out(b"No adapter"),
                    Some((_, 0)) => out(b"None paired"),
                    Some((used, known)) => {
                        out(&[b'0' + used.min(9)]);
                        out(b" of ");
                        out(&[b'0' + known.min(9)]);
                        out(b" in use");
                    }
                }
            }
            Row::Device => {
                out(b"Device           ");
                match setup.device {
                    Some(profile) => out(profile.name().as_bytes()),
                    None => {
                        out(b"Auto (");
                        out(self.device.profile.name().as_bytes());
                        out(b")");
                    }
                }
            }
            Row::Bright => {
                out(b"Brightness       ");
                match self.panel {
                    Some(percent) => share(percent.into(), out),
                    None => out(b"Not adjustable"),
                }
            }
            Row::Power => {
                out(b"Power profile    ");
                out(setup.power.name().as_bytes());
            }
            Row::Lid => {
                out(b"Lid closed       ");
                out(setup.lid.name().as_bytes());
            }
            Row::Vault(guard) => {
                let vault = setup.vault.as_ref();
                let yes = |is: bool, one: &'static [u8]| if is { one } else { b"None" };
                let (name, value): (&[u8], &[u8]) = match guard {
                    Guard::Passphrase => (b"Passphrase       ", yes(vault.is_some(), b"Set")),
                    Guard::Recovery => (b"Recovery key     ", yes(vault.is_some_and(|vault| vault.spare), b"There is one")),
                    Guard::Chip => (b"Key in the TPM   ", match vault {
                        Some(vault) if vault.chip => b"A part of it",
                        _ if self.tpm => b"No",
                        _ => b"No TPM",
                    }),
                    Guard::Files => (b"My files         ", match self.files {
                        Kind::Open => b"Not sealed",
                        Kind::Locked => b"Locked",
                        Kind::Sealed | Kind::Erasing(_) => b"Sealed",
                        Kind::Turning { opening: false, .. } => b"Being sealed",
                        Kind::Turning { opening: true, .. } => b"Being opened",
                    }),
                    Guard::Locks => (b"Locks by itself  ", if vault.is_some() && !setup.patient { b"On" } else { b"Off" }),
                };
                out(name);
                out(value);
            }
            Row::Screen | Row::Second => {
                let second = *row == Row::Second;
                out(if second { b"Second screen    " } else { b"Screen size      " });
                let info = screens[usize::from(second)];
                let mut text = [0u8; 11];
                out(match info.size {
                    Some(size) => screen_modes::text(size, &mut text),
                    None if info.offered != 0 => b"Off",
                    None => b"None",
                });
                if info.size.is_some() && info.offered == 0 {
                    out(b" (fixed)");
                }
            }
        }
        out(if chosen { b" \x1b[m\r\n" } else { b"\r\n" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_chooses_and_a_second_changes() {
        let mut s = Settings::new();
        // The title, and nothing above; then the rows.
        assert_eq!((s.click(0, false), s.click(1, false), s.click(-3, false), s.row), (None, None, None, 0));
        assert_eq!((s.click(4, false), s.row), (None, 2));
        assert_eq!((s.click(4, false), s.click(4, true)), (Some(RIGHT), Some(LEFT)));
        // Below them the rest, and then what is above.
        assert_eq!(s.click(2 + SHOWN as i32, false), Some(PAGE_DOWN));
        s.key(PAGE_DOWN, true, 1, Controls::default(), Ease::PLAIN);
        assert!(s.first > 0);
        assert_eq!(s.click(1, false), Some(PAGE_UP));
        assert_eq!((s.click(2, false), s.row), (None, s.first));
        assert_eq!(s.click(99, false), None);
    }

    pub fn layouts(place: usize) -> (KeyLayout, KeyLayout) {
        (KeyLayout::at(place), KeyLayout::Us)
    }

    fn text(s: &Settings, layout: &[u8], speed: u8) -> String {
        let mut bytes = Vec::new();
        s.text((layout, b"Greek"), speed, Controls::new(), Setup::PLAIN, [Info::default(); SCREENS], &mut |b: &[u8]| bytes.extend_from_slice(b));
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn up_and_down_choose_a_row_and_stop_at_the_ends() {
        let mut s = Settings::new();
        assert_eq!(s.selected(), Row::Layout);
        assert_eq!(s.key(UP, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
        assert_eq!(s.selected(), Row::Layout);
        assert_eq!(s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
        assert_eq!(s.selected(), Row::Speed);
        assert_eq!(s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
        assert_eq!(s.selected(), Row::Volume);
        s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!(s.selected(), Row::Mute);
        s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!(s.selected(), Row::Scale);
        for _ in 0..2 { s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN); }
        assert_eq!(s.selected(), Row::Second);
        s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!((s.selected(), s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN)), (Row::Other, Change::Other(1)));
        // The last row is where Down ends.
        for _ in above(Row::Other)..ROWS.len() { s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN); }
        assert_eq!((s.selected(), s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN)), (Row::Vault(Guard::Locks), Change::Vault(Guard::Locks)));
        for _ in above(Row::Second) + 1..above(Row::Vault(Guard::Locks)) { s.key(UP, true, 1, Controls::new(), Ease::PLAIN); }
        s.key(UP, true, 1, Controls::new(), Ease::PLAIN);
        // Releases and other keys do nothing.
        assert_eq!(s.key(UP, false, 1, Controls::new(), Ease::PLAIN), Change::None);
        assert_eq!(s.key(0x04, true, 1, Controls::new(), Ease::PLAIN), Change::None);
        assert_eq!(s.selected(), Row::Second);
    }

    #[test]
    fn changes_follow_the_selected_row() {
        let mut s = Settings::new();
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Layout(-1));
        for key in [RIGHT, ENTER, SPACE] {
            assert_eq!(s.key(key, true, 1, Controls::new(), Ease::PLAIN), Change::Layout(1));
        }
        s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), Change::Speed(2));
        assert_eq!(s.key(RIGHT, true, 2, Controls::new(), Ease::PLAIN), Change::Speed(3));
        assert_eq!(s.key(RIGHT, true, 3, Controls::new(), Ease::PLAIN), Change::Speed(1));
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Speed(3));
        assert_eq!(s.key(ENTER, true, 3, Controls::new(), Ease::PLAIN), Change::Speed(1));
        // An unknown speed starts from the first.
        assert_eq!(s.key(RIGHT, true, 9, Controls::new(), Ease::PLAIN), Change::Speed(2));
    }

    #[test]
    fn the_text_marks_the_selection_and_shows_the_values() {
        let mut s = Settings::new();
        let t = text(&s, b"Turkish Q", 2);
        assert!(t.contains("WolfSettings"));
        assert!(t.contains("\x1b[7m> Keyboard layout  Turkish Q \x1b[m"), "{t:?}");
        assert!(t.contains("   Pointer speed    2x\r\n"), "{t:?}");
        s.key(DOWN, true, 2, Controls::new(), Ease::PLAIN);
        let t = text(&s, b"US", 2);
        assert!(t.contains("   Keyboard layout  US\r\n"));
        assert!(t.contains("\x1b[7m> Pointer speed    2x \x1b[m"));
        // It starts by clearing the window, so a redraw replaces it.
        assert!(t.starts_with("\x1b[?25l\x1b[H\x1b[2J"));
    }

    #[test]
    fn values_go_to_the_file_and_come_back() {
        let mut out = [0u8; FILE_BYTES];
        for layout in 0..KeyLayout::COUNT {
            for speed in SPEEDS {
                let n = store(layouts(layout), speed, Controls::new(), Setup::PLAIN, 0, [None; 2], &mut out);
                assert_eq!(load(&out[..n]), Stored { layout: Some(KeyLayout::at(layout)), other: None, speed: Some(speed), volume: Some(100), muted: Some(false), setup: None, zone: None, screens: [None; 2] });
            }
        }
        let n = store(layouts(1), 2, Controls::new(), Setup::PLAIN, 0, [None; 2], &mut out);
        assert_eq!(&out[..n], b"layout=us\nspeed=2\nvolume=100\nmuted=0\n");
        let n = store(layouts(2), 3, Controls::new(), Setup::PLAIN, 0, [None; 2], &mut out);
        assert_eq!(&out[..n], b"layout=de\nspeed=3\nvolume=100\nmuted=0\n");
        // The other layout, if it is not the US one it always was.
        let n = store((KeyLayout::TurkishQ, KeyLayout::find(b"ja").unwrap()), 1, Controls::new(), Setup::PLAIN, 0, [None; 2], &mut out);
        assert!(out[..n].ends_with(b"\nother=ja\n"));
        assert_eq!(load(&out[..n]).other.map(KeyLayout::name), Some("Japanese"));
        // Written by hand: spaces, CRLF and other lines are fine.
        assert_eq!(load(b"# mine\r\n layout = tr-q \r\nspeed=3\r\n"), Stored { layout: Some(KeyLayout::at(0)), other: None, speed: Some(3), ..Stored::default() });
    }

    #[test]
    fn a_chosen_scale_is_shown_kept_and_checked() {
        let mut s = Settings::new();
        for _ in 0..4 { s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN); }
        assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), Change::Scale(0, 1));
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Scale(0, -1));
        let shown = |scale| {
            let mut bytes = Vec::new();
            s.text((b"US", b"US"), 1, Controls::new(), Setup { scales: [scale; 2], ..Setup::PLAIN }, [Info::default(); SCREENS], &mut |b: &[u8]| bytes.extend_from_slice(b));
            String::from_utf8(bytes).unwrap()
        };
        assert!(shown(0).contains("> Interface scale  Auto \x1b[m"));
        assert!(shown(150).contains("> Interface scale  150% \x1b[m"));
        let mut out = [0u8; FILE_BYTES];
        let n = store(layouts(0), 3, Controls::new(), Setup { scales: [400; 2], ..Setup::PLAIN }, 0, [None; 2], &mut out);
        assert_eq!(&out[..n], b"layout=tr-q\nspeed=3\nvolume=100\nmuted=0\nscale=400\n");
        assert_eq!(load(&out[..n]).setup.map(|s| s.scales), Some([400; 2]));
        for bad in [&b"scale=110"[..], b"scale=1000", b"scale=", b"scale=-1", b"scale=auto"] {
            assert_eq!(load(bad), Stored::default());
        }
        assert_eq!(load(b"scale=0").setup, Some(Setup::PLAIN));
    }

    #[test]
    fn a_damaged_file_changes_nothing_it_cannot_read() {
        assert_eq!(load(b""), Stored::default());
        assert_eq!(load(b"layout=dvorak\nspeed=9\nspeed=22\nspeed\n=us\n\xff\xfe"), Stored::default());
        assert_eq!(load(b"speed=2"), Stored { layout: None, speed: Some(2), ..Stored::default() });
        assert_ne!(stored_note(Some(true), false, false), stored_note(Some(false), false, false));
        assert!(stored_note(Some(true), true, false).ends_with(wolfos_model::net_policy::FILE.as_bytes()));
        assert!(stored_note(None, false, false).ends_with(FILE.as_bytes()));
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;
    use wolfos_model::lens::Look;
    use wolfos_model::screen_setup::{Place, Turn};
    use super::tests::layouts;
    #[test]
    fn persistent_audio_options_are_bounded_and_legacy_files_still_load() {
        let mut audio = Controls::new();
        audio.set_volume(35);
        audio.set_muted(true);
        let mut bytes = [0; FILE_BYTES];
        let n = store(layouts(1), 2, audio, Setup::PLAIN, 0, [None; 2], &mut bytes);
        assert_eq!(load(&bytes[..n]), Stored { layout: Some(KeyLayout::at(1)), other: None, speed: Some(2), volume: Some(35), muted: Some(true), setup: None, zone: None, screens: [None; 2] });
        assert_eq!(load(b"volume=101\nvolume=-1\nmuted=2\nmic=allow\n"), Stored::default());
        assert_eq!(load(b"volume=0\nvolume=999\nmuted=1\n"), Stored { volume: Some(0), muted: Some(true), ..Stored::default() });
        let mut state = Settings::new();
        state.key(DOWN, true, 1, audio, Ease::PLAIN);
        state.key(DOWN, true, 1, audio, Ease::PLAIN);
        assert_eq!(state.key(LEFT, true, 1, audio, Ease::PLAIN), Change::Volume(30));
        audio.set_volume(0);
        assert_eq!(state.key(LEFT, true, 1, audio, Ease::PLAIN), Change::Volume(0));
        state.key(DOWN, true, 1, audio, Ease::PLAIN);
        assert_eq!(state.key(RIGHT, true, 1, audio, Ease::PLAIN), Change::Mute(false));
    }

    #[test]
    fn the_window_goes_along_with_the_chosen_row() {
        let mut s = Settings::new();
        let shown = |s: &Settings| {
            let mut out = Vec::new();
            s.text((b"US", b"US"), 1, Controls::new(), Setup::PLAIN, [Info::default(); SCREENS], &mut |b: &[u8]| out.extend_from_slice(b));
            String::from_utf8(out).unwrap()
        };
        let lines = shown(&s).lines().count();
        assert_eq!(lines, SHOWN + 7);
        let rest = ROWS.len() - SHOWN;
        assert!(shown(&s).contains(&format!("\r\n   ↓ {rest} more\r\n")) && !shown(&s).contains('↑'));
        for key in [DOWN; ROWS.len() - 1].into_iter().chain([UP; ROWS.len() - 1]).chain([END, HOME, PAGE_DOWN, PAGE_DOWN, PAGE_UP, PAGE_UP]) {
            assert_eq!(s.key(key, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
            let text = shown(&s);
            assert_eq!((text.matches("\x1b[7m> ").count(), text.lines().count()), (1, lines), "{text}");
        }
        s.key(END, true, 1, Controls::new(), Ease::PLAIN);
        assert!(shown(&s).contains(&format!("\r\n   ↑ {rest} more\r\n")) && !shown(&s).contains('↓') && s.selected() == Row::Vault(Guard::Locks));
        assert!(shown(&s).contains("no admitted device"));
        s.sound = true;
        assert!(shown(&s).contains("Audio: WolfAudio\r\n"));
        let mut all = Vec::new();
        s.all((b"US", b"US"), 1, Controls::new(), Setup::PLAIN, [Info::default(); SCREENS], &mut |b: &[u8]| all.extend_from_slice(b));
        assert_eq!(String::from_utf8(all).unwrap().lines().count(), ROWS.len());
    }

    #[test]
    fn a_time_zone_is_kept_and_the_longest_file_fits() {
        let all = Setup { words: Language::English, scales: [400, 300], turns: [Turn::ThreeQuarters, Turn::Half], place: Place::Mirror, primary: 1, apart: true, keep: true, quiet: true, letters: 200, device: Some(Profile::Workstation), power: wolfos_model::power_policy::Profile::Performance, lid: wolfos_model::power_policy::Lid::Nothing, bright: 100, exposed: true, vault: Some(wolfos_model::vault::Record { cost: wolfos_model::argon2id::Cost { blocks: 65536, passes: 3 }, salt: [255; 16], public: [255; 32], chip: false, spare: true }), patient: true, ease: Ease { light: true, accent: Accent::Berry, plain: true, contrast: true, sticky: true, pointer: 150, zoom: 800, look: Look::Strip, reader: true, language: Language::Turkish, rate: 400, loud: 90, keys: true, slow: 900, bounce: 900, ink: wolfos_model::comfort::Ink::Yellow, filter: Filter::Green, alert: Alert::Flash, calm: true, edges: Edges::Bgr, board: Show::Auto.next(-1) } };
        let mut out = [0u8; FILE_BYTES];
        let n = store((KeyLayout::TurkishQ, KeyLayout::find(b"us-intl").unwrap()), 3, Controls::new(), all, -570, [Some(Some((7680, 4320))); 2], &mut out);
        assert_eq!(&out[..n], b"layout=tr-q\nspeed=3\nvolume=100\nmuted=0\nscale=400\nscale2=300\nturn=270\nturn2=180\nsecond=mirror\nprimary=2\ntext=200\ntheme=light\ncontrast=1\nsticky=1\nreader=1\nmousekeys=1\napart=1\nwindows=kept\nquiet=1\nmotion=0\neffects=0\npointer=150\nmagnify=800\nvoicespeed=400\nvoicevolume=090\nslowkeys=900\nbouncekeys=900\nvoice=tr\nmagnifier=strip\npointercolour=yellow\ncolourfilter=green\nletteredges=bgr\nalerts=flash\nscreenkeys=off\naccent=berry\nbrightness=100\ndevice=workstation\nvault=030000010003ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\nautolock=0\nlanguage=en\npower=performance\nlid=nothing\nhibernation=unprotected\nzone=-09:30\nother=us-intl\nscreen=7680x4320\nscreen2=7680x4320\n");
        assert_eq!((load(&out[..n]).zone, load(&out[..n]).setup), (Some(-570), Some(all)));
        assert_eq!(load(b"zone=+3\nzone=+15:00\n").zone, None);
    }

    #[test]
    fn every_row_is_there_in_the_language_chosen() {
        let rows = |words| {
            let mut s = Settings::new();
            (s.net.state, s.sound) = (NetNow::Connected, true);
            let mut all = Vec::new();
            s.all((b"US", b"US"), 1, Controls::new(), Setup { words, ..Setup::PLAIN }, [Info::default(); SCREENS], &mut |b: &[u8]| all.extend_from_slice(b));
            String::from_utf8(all).unwrap()
        };
        let (english, turkish) = (rows(Language::English), rows(Language::Turkish));
        assert_eq!(turkish.lines().count(), ROWS.len());
        for ((row, english), turkish) in ROWS.iter().zip(english.lines()).zip(turkish.lines()) {
            let english = english.replace("\x1b[7m> ", "  ").replace("\x1b[m", "");
            let turkish = turkish.replace("\x1b[7m> ", "  ").replace("\x1b[m", "");
            assert!(turkish != english, "{english}");
            assert!(turkish.trim_end().chars().count() <= 40, "{turkish}");
            // What it is set to begins in the same column.
            if *row != Row::Primary {
                let at = |line: &str| line.chars().skip(18).take(3).collect::<String>();
                assert!(at(&turkish).starts_with(' ') || at(&turkish).chars().nth(1) == Some(' '), "{turkish:?}");
            }
        }
        // The names the window itself has around them.
        let mut text = Vec::new();
        Settings::new().text((b"US", b"US"), 1, Controls::new(), Setup { words: Language::Turkish, ..Setup::PLAIN }, [Info::default(); SCREENS], &mut |b: &[u8]| text.extend_from_slice(b));
        let text = String::from_utf8(text).unwrap();
        for part in [" tane daha\r\n", "Yenileme hızı", "Ses: izinli aygıt yok\r\n", "Yukarı/Aşağı seç, Sol/Sağ değiştir"] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn quick_settings_are_the_same_ones() {
        let s = Settings::new();
        for (n, row) in QUICK.into_iter().enumerate() {
            let chosen = Settings { row: above(row), ..s };
            for key in [LEFT, RIGHT, ENTER] {
                let change = s.quick_key(n, key, 1, Controls::new(), Ease::PLAIN);
                assert!(change != Change::None && change == Settings { ..chosen }.key(key, true, 1, Controls::new(), Ease::PLAIN), "{row:?}");
            }
            let (mut one, mut all) = (vec![], vec![]);
            s.quick(n, false, (b"US", b"US"), 1, Controls::new(), Setup::PLAIN, [Info::default(); SCREENS], &mut |b: &[u8]| one.extend_from_slice(b));
            s.all((b"US", b"US"), 1, Controls::new(), Setup::PLAIN, [Info::default(); SCREENS], &mut |b: &[u8]| all.extend_from_slice(b));
            let all = String::from_utf8(all).unwrap().replace(" \x1b[7m> ", "   ").replace(" \x1b[m", "");
            assert!(all.contains(std::str::from_utf8(&one).unwrap()), "{row:?}");
        }
    }

    #[test]
    fn how_the_screens_stand_is_shown_and_changed() {
        let mut s = Settings::new();
        let setup = Setup { words: Language::English, scales: [100, 75], turns: [Turn::None, Turn::Quarter], place: Place::Left, primary: 1, apart: true, keep: true, quiet: true, letters: 150, device: Some(Profile::TwoInOne), power: wolfos_model::power_policy::Profile::Saver, lid: wolfos_model::power_policy::Lid::PowerOff, bright: 0, exposed: false, vault: Some(wolfos_model::vault::Record { cost: wolfos_model::argon2id::Cost { blocks: 65536, passes: 3 }, salt: [255; 16], public: [255; 32], chip: false, spare: false }), patient: true, ease: Ease { light: true, accent: Accent::Frost, plain: true, contrast: true, sticky: false, pointer: 200, zoom: 300, look: Look::Glass, reader: true, language: Language::Turkish, rate: 75, loud: 5, keys: false, slow: 300, bounce: 0, ink: wolfos_model::comfort::Ink::Pink, filter: Filter::Blue, alert: Alert::Both, calm: true, edges: Edges::Rgb, board: Show::On } };
        let mut shown = Vec::new();
        s.text((b"US", b"US"), 1, Controls::new(), setup, [Info::default(); SCREENS], &mut |b: &[u8]| shown.extend_from_slice(b));
        s.all((b"US", b"US"), 1, Controls::new(), setup, [Info::default(); SCREENS], &mut |b: &[u8]| shown.extend_from_slice(b));
        let shown = String::from_utf8(shown).unwrap();
        for row in ["Second scale     75%", "Screen turned    0 degrees", "Second turned    90 degrees", "Second's place   left", "Bars and menu on screen 2", "Desktops         Each screen's", "Windows at start As left", "Do not disturb   On", "Text size        150%", "Letter edges     Stripes, red first", "Colours          Light", "Accent colour    Frost", "Effects          None, for speed", "High contrast    On", "Colour filter    For blue-blind eyes", "Sticky keys      Off", "Slow keys        300 ms", "Bounce keys      Off", "Pointer colour   pink", "Motion           Off", "Notices also     Light up and sound", "Pointer size     200%", "Magnifier        300%", "Magnifier shape  lens", "Screen reader    On", "Reader voice     Türkçe", "Voice speed      75%", "Voice volume     5%", "Mouse keys       Off", "Screen keyboard  On", "Device           2-in-1", "Power profile    Power saver", "Lid closed       Power off"] {
            assert!(shown.contains(&format!("   {row}\r\n")), "{row}: {shown}");
        }
        assert!(shown.contains("Refresh rate: the screen's own"));
        for _ in 0..8 { s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN); }
        for want in [Change::Scale(1, 1), Change::Turn(0, 1), Change::Turn(1, 1), Change::Place(1), Change::Primary, Change::Apart, Change::Keep, Change::Quiet, Change::Words(1), Change::Letters(1), Change::Ease(Ease { edges: Edges::Rgb, ..Ease::PLAIN }),
            Change::Ease(Ease { light: true, ..Ease::PLAIN }), Change::Ease(Ease { accent: Accent::Frost, ..Ease::PLAIN }), Change::Ease(Ease { plain: true, ..Ease::PLAIN }), Change::Ease(Ease { contrast: true, ..Ease::PLAIN }), Change::Ease(Ease { filter: Filter::Red, ..Ease::PLAIN }),
            Change::Ease(Ease { sticky: true, ..Ease::PLAIN }), Change::Ease(Ease { slow: 300, ..Ease::PLAIN }), Change::Ease(Ease { bounce: 300, ..Ease::PLAIN }),
            Change::Ease(Ease { pointer: 150, ..Ease::PLAIN }), Change::Ease(Ease { ink: wolfos_model::comfort::Ink::Black, ..Ease::PLAIN }), Change::Ease(Ease { calm: true, ..Ease::PLAIN }), Change::Ease(Ease { alert: Alert::Flash, ..Ease::PLAIN }),
            Change::Ease(Ease { zoom: 150, ..Ease::PLAIN }), Change::Ease(Ease { look: Look::Glass, ..Ease::PLAIN }), Change::Ease(Ease { reader: true, ..Ease::PLAIN }),
            Change::Ease(Ease { language: Language::Turkish, ..Ease::PLAIN }), Change::Ease(Ease { rate: 150, ..Ease::PLAIN }), Change::Ease(Ease::PLAIN), Change::Ease(Ease { keys: true, ..Ease::PLAIN }),
            Change::Ease(Ease { board: Show::On, ..Ease::PLAIN }),
        ] {
            assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), want);
            s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        }
        assert_eq!(s.selected(), Row::Network);
        s.key(UP, true, 1, Controls::new(), Ease::PLAIN);
        s.key(UP, true, 1, Controls::new(), Ease::PLAIN);
        s.key(UP, true, 1, Controls::new(), Ease::PLAIN);
        for (loud, less) in [(100, 90), (5, 0), (0, 0)] {
            assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease { loud, ..Ease::PLAIN }), Change::Ease(Ease { loud: less, ..Ease::PLAIN }));
        }
        for _ in 0..5 { s.key(UP, true, 1, Controls::new(), Ease::PLAIN); }
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Ease(Ease { zoom: 800, ..Ease::PLAIN }));
        for _ in 0..4 { s.key(UP, true, 1, Controls::new(), Ease::PLAIN); }
        let set = Ease { contrast: true, sticky: true, pointer: 100, ..Ease::PLAIN };
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), set), Change::Ease(Ease { pointer: 200, ..set }));
    }

    #[test]
    fn the_network_is_shown_and_changed() {
        let mut s = Settings::new();
        s.net = Net { off: false, state: NetNow::Connected, apps: [Access::Ask, Access::Allow, Access::ServeAll, Access::Block], rules: 12 };
        let shown = |s: &Settings| {
            let mut out = Vec::new();
            s.all((b"US", b"US"), 1, Controls::new(), Setup::PLAIN, [Info::default(); SCREENS], &mut |b: &[u8]| out.extend_from_slice(b));
            String::from_utf8(out).unwrap()
        };
        for row in ["Network          On (connected)", "  fetch          Asks", "  get            Allowed", "  ask            Serves everybody", "  serve          Blocked", "Firewall rules   12"] {
            assert!(shown(&s).contains(&format!("   {row}\r\n")), "{row}: {}", shown(&s));
        }
        for (state, said) in [(NetNow::NoDevice, "no device"), (NetNow::NoLink, "no cable"), (NetNow::NoAddress, "no address")] {
            s.net = Net { state, rules: 3, ..Net::default() };
            assert!(shown(&s).contains(&format!("Network          On ({said})\r\n")) && shown(&s).contains("Firewall rules   3\r\n"));
        }
        s.net.off = true;
        assert!(shown(&s).contains("Network          Off\r\n"));
        for (radio, said) in [(None, "No adapter"), (Some((0, 0)), "None paired"), (Some((1, 3)), "1 of 3 in use")] {
            s.radio = radio;
            assert!(shown(&s).contains(&format!("Bluetooth        {said}\r\n")));
        }
        s.key(END, true, 1, Controls::new(), Ease::PLAIN);
        for guard in [Guard::Locks, Guard::Files, Guard::Chip, Guard::Recovery, Guard::Passphrase] {
            assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Vault(guard));
            s.key(UP, true, 1, Controls::new(), Ease::PLAIN);
        }
        for want in [Change::Lid(-1), Change::Power(-1), Change::Bright(-1), Change::Device(-1), Change::Radio, Change::None, Change::App(3, -1), Change::App(2, -1), Change::App(1, -1), Change::App(0, -1), Change::Network] {
            assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), want);
            s.key(UP, true, 1, Controls::new(), Ease::PLAIN);
        }
    }

    #[test]
    fn screen_sizes_are_shown_stepped_and_kept() {
        let mut out = [0u8; FILE_BYTES];
        let n = store(layouts(1), 1, Controls::new(), Setup::PLAIN, 0, [None, Some(None)], &mut out);
        assert_eq!(&out[..n], b"layout=us\nspeed=1\nvolume=100\nmuted=0\nscreen2=off\n");
        assert_eq!(load(&out[..n]).screens, [None, Some(None)]);
        assert_eq!(load(b"screen=1920x1080\nscreen2=640x480").screens, [Some(Some((1920, 1080))), Some(Some((640, 480)))]);
        assert_eq!(load(b"screen=off\nscreen=big\nscreen2=\nscreen3=640x480").screens, [None; 2]);
        let mut s = Settings::new();
        for _ in 0..5 { s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN); }
        assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), Change::Screen(0, 1));
        let shown = |s: &Settings, screens| {
            let mut bytes = Vec::new();
            s.text((b"US", b"US"), 1, Controls::new(), Setup::PLAIN, screens, &mut |b: &[u8]| bytes.extend_from_slice(b));
            String::from_utf8(bytes).unwrap()
        };
        let on = Info { size: Some((1920, 1080)), offered: 0x7f, millimetres: None };
        let t = shown(&s, [on, Info { size: None, ..on }]);
        assert!(t.contains("> Screen size      1920x1080 \x1b[m") && t.contains("   Second screen    Off\r\n"), "{t:?}");
        s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Screen(1, -1));
        let t = shown(&s, [Info { offered: 0, ..on }, Info::default()]);
        assert!(t.contains("Screen size      1920x1080 (fixed)\r\n") && t.contains("> Second screen    None \x1b[m"), "{t:?}");
    }
}
