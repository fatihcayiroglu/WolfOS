//! WolfSettings (ADR-0332, ADR-0622): the desktop's settings application.
//! Settings by what they are about, chosen with Up and Down and changed with
//! Left, Right, Enter or Space, found by typing a part of their name; the
//! desktop applies each change at once and keeps the values in a file, `FILE`, on its WolfFS volume. Pure: it keeps the
//! selection and turns keys into changes, the screen into text, and the
//! values into the file's text and back.

use core::fmt::Write;

use wolfos_model::gpt::Part;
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
use wolfos_model::civil_time::{MAX_ZONE, parse_zone, zone_text};
use wolfos_model::screen_modes::{self, Info, SCREENS};
use wolfos_model::screen_setup::Setup;
use wolfos_model::file_seal::Kind;
use wolfos_model::theme::{Accent, Wall};
use wolfos_model::habits::{Habits, OPENS, Opener};
#[cfg(test)]
use wolfos_model::habits::Shade;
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
const BACKSPACE: u16 = 0x2a;
const ESCAPE: u16 = 0x29;

/// The window's grid, and the columns of it that name what there are settings
/// about.
pub const COLS: usize = 66;
pub const HEIGHT: usize = 22;
pub const SIDE: usize = 19;
/// The row of the first setting, and how many show at once; what is found may
/// be more.
pub const FIRST: usize = 2;
pub const SHOWN: usize = 15;
/// The first of the two rows that say what the chosen setting is for.
pub const HELP: usize = FIRST + SHOWN + 1;
/// The most letters that are looked for.
const SOUGHT: usize = 24;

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
    /// How large the terminal's and the editor's letters are (ADR-0621).
    Type,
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
    /// What is plugged into USB; WolfMonitor has the page.
    Plugged,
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
    /// What the machine says and nobody chooses (ADR-0622).
    About(About),
    /// What is behind the windows, and their mouse, clock, files and keys
    /// (ADR-0627).
    Wall,
    Left,
    Paper,
    Pair,
    Shade,
    Zone,
    Clock,
    Opens(usize),
    /// The colours of programs of other systems (ADR-0629).
    Foreign,
    Key(usize),
    /// What a command of WolfTerminal does, there for all to see.
    Do(Task),
}

/// Commands that a setting starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Store,
    Packages,
    People,
    SignOut,
    Date,
    Check,
    Update,
    Back,
}

impl Task {
    pub const fn command(self) -> &'static str {
        match self {
            Self::Store => "run store &",
            Self::Packages => "pkg list",
            Self::People => "people",
            Self::SignOut => "signout",
            Self::Date => "date",
            Self::Check => "disk check",
            Self::Update => "disk update",
            Self::Back => "disk rollback",
        }
    }
}

/// The WolfOS that is on the disk its files are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct System {
    /// Which of the two places starts, 0 or 1.
    pub starts: u8,
    /// The other one is kept as the version before.
    pub before: bool,
    pub trial: bool,
    pub gave_up: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    /// How often the screen shows a new picture.
    Rate,
    /// The sound device, whether there is one.
    Audio,
    Microphone,
    Wifi,
    Place,
    /// The disk they are on, and its partitions.
    Disk,
    Part(usize),
    Room,
    Battery,
    Sleep,
    Version,
    Processor,
    Memory,
    Machine,
    /// The installed system, and the one before it.
    System,
    Before,
}

/// What the rows about the machine show. Nothing is guessed: what is not
/// known is said not to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub build: &'static str,
    pub cpu: &'static str,
    pub cpus: usize,
    /// Free and all, in MiB.
    pub memory: (u64, u64),
    pub virtual_by: &'static str,
    pub on_disk: bool,
    /// Free and all, in KiB, if the volume can be read.
    pub room: Option<(u64, u64)>,
    /// The disk's KiB, and its partitions, if it has any: what they are for
    /// and their KiB.
    pub disk: Option<u64>,
    pub parts: [Option<(Part, u64)>; 2],
    /// In percent, and whether it is being charged.
    pub battery: Option<(u8, bool)>,
    pub no_sleep: Option<&'static str>,
    pub system: Option<System>,
}

impl Row {
    /// What it is called.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Layout => "Keyboard layout",
            Self::Words => "Language",
            Self::Speed => "Pointer speed",
            Self::Volume => "Output volume",
            Self::Mute => "Output mute",
            Self::Scale => "Interface scale",
            Self::Screen => "Screen size",
            Self::Second => "Second screen",
            Self::Other => "GUI+Space layout",
            Self::SecondScale => "Second scale",
            Self::Turn(0) => "Screen turned",
            Self::Turn(_) => "Second turned",
            Self::Place => "Second's place",
            Self::Primary => "Bars and menu on screen",
            Self::Apart => "Desktops",
            Self::Keep => "Windows at start",
            Self::Quiet => "Do not disturb",
            Self::Letters => "Text size",
            Self::Type => "Terminal text",
            Self::Colours => "Colours",
            Self::Accent => "Accent colour",
            Self::Effects => "Effects",
            Self::Contrast => "High contrast",
            Self::Sticky => "Sticky keys",
            Self::Pointer => "Pointer size",
            Self::Slow => "Slow keys",
            Self::Bounce => "Bounce keys",
            Self::Ink => "Pointer colour",
            Self::Filter => "Colour filter",
            Self::Alert => "Notices also",
            Self::Edges => "Letter edges",
            Self::Motion => "Motion",
            Self::Magnifier => "Magnifier",
            Self::Look => "Magnifier shape",
            Self::Reader => "Screen reader",
            Self::Voice => "Reader voice",
            Self::Rate => "Voice speed",
            Self::Loud => "Voice volume",
            Self::Keys => "Mouse keys",
            Self::Board => "Screen keyboard",
            Self::Network => "Network",
            Self::App(app) => NET_APPS[app],
            Self::Rules => "Firewall rules",
            Self::Radio => "Bluetooth",
            Self::Device => "Device",
            Self::Bright => "Brightness",
            Self::Power => "Power profile",
            Self::Lid => "Lid closed",
            Self::Vault(Guard::Passphrase) => "Passphrase",
            Self::Vault(Guard::Recovery) => "Recovery key",
            Self::Vault(Guard::Chip) => "Key in the TPM",
            Self::Vault(Guard::Files) => "My files",
            Self::Vault(Guard::Locks) => "Locks by itself",
            Self::About(About::Rate) => "Refresh rate",
            Self::About(About::Audio) => "Sound device",
            Self::About(About::Microphone) => "Microphone",
            Self::About(About::Wifi) => "Wi-Fi",
            Self::About(About::Disk) => "Disk",
            Self::About(About::Part(0)) => "Partition 1",
            Self::About(About::Part(_)) => "Partition 2",
            Self::About(About::Place) => "Files are on",
            Self::About(About::Room) => "Room for files",
            Self::About(About::Battery) => "Battery",
            Self::About(About::Sleep) => "Sleep",
            Self::About(About::Version) => "WolfOS build",
            Self::About(About::Processor) => "Processors",
            Self::About(About::Memory) => "Memory",
            Self::About(About::Machine) => "Machine",
            Self::About(About::System) => "WolfOS on disk",
            Self::About(About::Before) => "Version before",
            Self::Wall => "Wallpaper",
            Self::Left => "Main button",
            Self::Paper => "Wheel",
            Self::Pair => "Double press",
            Self::Shade => "Terminal look",
            Self::Plugged => "USB devices",
            Self::Zone => "Time zone",
            Self::Clock => "Clock",
            Self::Opens(kind) => ["Pictures", "Sounds", "Texts", "Web pages"][kind],
            Self::Foreign => "Other systems",
            Self::Key(key) => ["Notices", "What was copied", "The taskbar", "Lock", "Read it all", "To a question", "Reader waits"][key],
            Self::Do(Task::Store) => "WolfStore",
            Self::Do(Task::Packages) => "Installed",
            Self::Do(Task::People) => "Who uses it",
            Self::Do(Task::SignOut) => "Sign out",
            Self::Do(Task::Date) => "Date and time",
            Self::Do(Task::Check) => "Check files",
            Self::Do(Task::Update) => "Update",
            Self::Do(Task::Back) => "Go back",
        }
    }

    /// What it does, in a sentence or two.
    pub const fn help(self) -> &'static str {
        match self {
            Self::Layout => "What the keys write. Applies at once.",
            Self::Words => "The language the desktop and its programs write in.",
            Self::Speed => "How far the pointer goes for a mouse's or a touchpad's movement.",
            Self::Volume => "How loud all programs are together.",
            Self::Mute => "Silences every program until it is switched off again.",
            Self::Scale => "How large everything on the first screen is. Auto goes by its size.",
            Self::Screen => "How many pixels the screen shows. A new size goes back by itself unless you keep it.",
            Self::Second => "The second screen's size, or off.",
            Self::Other => "The layout Left GUI and Space change to and back.",
            Self::SecondScale => "How large everything on the second screen is.",
            Self::Turn(0) => "How the first screen stands.",
            Self::Turn(_) => "How the second screen stands.",
            Self::Place => "Where the second screen is beside the first, or that both show the same.",
            Self::Primary => "Which screen has the bars and the menu.",
            Self::Apart => "Whether each screen changes its desktops by itself.",
            Self::Keep => "Whether the next start opens the windows as you left them.",
            Self::Quiet => "Notices are only kept in the list. Those about safety and devices still show.",
            Self::Letters => "How large the desktop's windows write.",
            Self::Type => "How large WolfTerminal and WolfEditor write; also Ctrl with plus, minus and 0.",
            Self::Colours => "Dark or light windows. Programs that ask are told.",
            Self::Accent => "The colour of what is chosen and what is on.",
            Self::Effects => "Shadows, glass and the landscape. Without them slow machines draw less.",
            Self::Contrast => "Black, white and strong lines, with no shadows.",
            Self::Sticky => "Shift, Ctrl, Alt and GUI wait for the next key, so that one finger is enough.",
            Self::Pointer => "How large the pointer is.",
            Self::Slow => "A key counts only when it is held this long.",
            Self::Bounce => "The same key counts again only after this long.",
            Self::Ink => "The colour of the pointer.",
            Self::Filter => "Changes all colours so that eyes that miss some can tell them apart.",
            Self::Alert => "What else tells of a notice, for who does not see or hear it.",
            Self::Edges => "How letters are smoothed. Stripes are for screens whose pixels lie so.",
            Self::Motion => "Whether windows are seen to go where they go.",
            Self::Magnifier => "Shows what is around the pointer or the keys larger; also Left GUI, plus and minus.",
            Self::Look => "All of the screen, a lens or a strip.",
            Self::Reader => "Says aloud where the keyboard is and what stands there.",
            Self::Voice => "The language the screen reader speaks.",
            Self::Rate => "How fast the screen reader speaks.",
            Self::Loud => "How loud the screen reader speaks.",
            Self::Keys => "The number pad moves the pointer.",
            Self::Board => "Keys on the screen, for a finger or the pointer.",
            Self::Network => "Off, no program reaches the network, whatever it was allowed.",
            Self::App(_) => "What this program may do in the network without asking you.",
            Self::Rules => "Rules are made in WolfTerminal: net rule.",
            Self::Radio => "Opens WolfMonitor's page of Bluetooth devices.",
            Self::Device => "What kind of machine this is; Auto believes the firmware.",
            Self::Bright => "How bright the machine's own screen is.",
            Self::Power => "Whether long life or speed comes first.",
            Self::Lid => "What happens when the lid is closed.",
            Self::Vault(Guard::Passphrase) => "Locks the desktop and guards the key of your files.",
            Self::Vault(Guard::Recovery) => "Opens what the passphrase opens, should you forget it. Shown once.",
            Self::Vault(Guard::Chip) => "A part of the key stays in this machine: its disk alone cannot be tried elsewhere.",
            Self::Vault(Guard::Files) => "Sealed, only your passphrase opens them, their names too.",
            Self::Vault(Guard::Locks) => "Locks the desktop when nobody has used it for a while.",
            Self::About(About::Rate) => "How often the screen shows a new picture. WolfOS leaves it as the screen has it.",
            Self::About(About::Audio) => "All sound goes to this one. WolfOS uses one sound device, so there is no other to choose.",
            Self::About(About::Microphone) => "Programs hear the microphone only when you allow it: mic allow PID in WolfTerminal.",
            Self::About(About::Wifi) => "WolfOS has no driver for Wi-Fi yet. The network comes by cable.",
            Self::About(About::Disk) => "The disk your files are on. WolfOS uses one, and leaves all others alone.",
            Self::About(About::Part(_)) => "What this part of the disk is for. Installing WolfOS makes them.",
            Self::About(About::Place) => "Where your files and settings are kept.",
            Self::About(About::Room) => "How much of your files' volume is free.",
            Self::About(About::Battery) => "The charge the firmware tells.",
            Self::About(About::Sleep) => "Whether this machine can sleep; sleep in WolfTerminal says why not.",
            Self::About(About::Version) => "The source this system was built from.",
            Self::About(About::Processor) => "How many work and what they call themselves.",
            Self::About(About::Memory) => "What no program and no file takes now.",
            Self::About(About::Machine) => "What the firmware and the processor say it is.",
            Self::About(About::System) => "Which of its two places the disk starts WolfOS from.",
            Self::About(About::Before) => "Kept until the next update, should the new one not suit you.",
            Self::Wall => "What is behind the windows. One colour takes the least work.",
            Self::Left => "Which mouse button chooses; the other one shows menus.",
            Self::Paper => "Whether the wheel moves the bar, or the page as fingers do.",
            Self::Shade => "What WolfTerminal writes with and on. High contrast has its own.",
            Self::Plugged => "Opens WolfMonitor's page of devices, with what each is and what drives it.",
            Self::Pair => "How soon the second press must come to count with the first.",
            Self::Zone => "How far the clock here is from UTC.",
            Self::Clock => "How the bar's clock counts the hours.",
            Self::Opens(_) => "What opens these files. A right click on one offers the others.",
            Self::Foreign => "Programs for Linux, Windows and macOS, from their next start.",
            Self::Key(_) => "Enter, then the letter that does it with Left GUI. Another's letter is exchanged.",
            Self::Do(Task::Store) => "Gets, updates and removes programs from publishers you trust.",
            Self::Do(Task::Packages) => "Lists what was installed; pkg remove NAME takes it away.",
            Self::Do(Task::People) => "Lists who has files here; people add NAME and people remove NAME change it.",
            Self::Do(Task::SignOut) => "Closes your programs, for the next person.",
            Self::Do(Task::Date) => "Shows the day and time. WolfOS reads the machine's clock and does not set it.",
            Self::Do(Task::Check) => "Reads every file and compares it with its checksum.",
            Self::Do(Task::Update) => "Puts the WolfOS you started from another medium on this disk. The one before is kept.",
            Self::Do(Task::Back) => "Has the disk start the version before again.",
        }
    }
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

const ROWS: [Row; 101] = [
    Row::Layout, Row::Speed, Row::Other, Row::Pointer, Row::Ink, Row::Left, Row::Paper, Row::Pair,
    Row::Key(0), Row::Key(1), Row::Key(2), Row::Key(3), Row::Key(4), Row::Key(5), Row::Key(6),
    Row::Scale, Row::Screen, Row::Turn(0), Row::Bright, Row::Second, Row::SecondScale, Row::Turn(1), Row::Place, Row::Primary, Row::Apart, Row::About(About::Rate),
    Row::Volume, Row::Mute, Row::About(About::Audio), Row::About(About::Microphone),
    Row::Network, Row::App(0), Row::App(1), Row::App(2), Row::App(3), Row::Rules, Row::About(About::Wifi), Row::Radio,
    Row::Colours, Row::Accent, Row::Wall, Row::Effects, Row::Motion, Row::Letters, Row::Type, Row::Shade, Row::Edges, Row::Quiet, Row::Keep,
    Row::Contrast, Row::Filter, Row::Magnifier, Row::Look, Row::Reader, Row::Voice, Row::Rate, Row::Loud, Row::Alert, Row::Sticky, Row::Slow, Row::Bounce, Row::Keys, Row::Board,
    Row::Opens(0), Row::Opens(1), Row::Opens(2), Row::Opens(3), Row::Foreign, Row::Do(Task::Store), Row::Do(Task::Packages),
    Row::About(About::Place), Row::About(About::Room), Row::About(About::Disk), Row::About(About::Part(0)), Row::About(About::Part(1)), Row::Plugged, Row::Vault(Guard::Files),
    Row::Do(Task::People), Row::Do(Task::SignOut),
    Row::Vault(Guard::Passphrase), Row::Vault(Guard::Recovery), Row::Vault(Guard::Chip), Row::Vault(Guard::Locks),
    Row::Power, Row::Lid, Row::About(About::Battery), Row::About(About::Sleep),
    Row::Words, Row::Zone, Row::Clock, Row::Do(Task::Date),
    Row::About(About::System), Row::About(About::Before), Row::Do(Task::Update), Row::Do(Task::Back), Row::Do(Task::Check),
    Row::Device, Row::About(About::Version), Row::About(About::Processor), Row::About(About::Memory), Row::About(About::Machine),
];

/// What settings are about, in the order of `ROWS`, with how many there are.
pub const KINDS: [(&str, Icon, usize); 15] = [
    ("Input devices", Icon::Keyboard, 8), ("Shortcuts", Icon::Terminal, 7), ("Display", Icon::Screen, 11), ("Sound", Icon::Sound, 4), ("Network", Icon::Network, 8), ("Personalisation", Icon::Colours, 11),
    ("Accessibility", Icon::Search, 14), ("Applications", Icon::Program, 7), ("Storage", Icon::Archive, 7), ("Users", Icon::Person, 2), ("Security", Icon::Shield, 4), ("Power", Icon::Power, 4), ("Date and region", Icon::Bell, 4), ("Recovery", Icon::Restart, 5), ("System", Icon::Monitor, 5),
];

/// The first setting of a kind, and the one after its last.
const fn of_kind(kind: usize) -> (usize, usize) {
    let (mut n, mut first) = (0, 0);
    while n < kind {
        first += KINDS[n].2;
        n += 1;
    }
    (first, first + KINDS[kind].2)
}
const _: () = assert!(of_kind(KINDS.len() - 1).1 == ROWS.len() && ROWS.len() <= 128);

/// Which kind the setting `row` is of.
fn kind_of(row: usize) -> usize {
    (0..KINDS.len()).find(|&kind| row < of_kind(kind).1).unwrap_or(0)
}

/// The settings that are also in the panel with the notices (ADR-0499).
pub const QUICK: [Row; 8] = [Row::Volume, Row::Mute, Row::Network, Row::Layout, Row::Colours, Row::Contrast, Row::Reader, Row::Quiet];

/// The pause `step` places after `ms`.
fn pause(ms: u16, step: isize) -> u16 {
    let at = PAUSES.iter().position(|&own| own == ms).unwrap_or(0) as isize;
    PAUSES[(at + step).rem_euclid(PAUSES.len() as isize) as usize]
}

impl Settings {
    /// Whether it shows those about `kind`, or some that were found.
    pub fn about(&self, kind: &str) -> bool {
        self.long != 0 || KINDS[kind_of(self.row)].0 == kind
    }

    /// Show the settings about `kind`, by its name in `KINDS`.
    pub fn show_kind(&mut self, kind: &str) {
        if let Some(kind) = KINDS.iter().position(|own| own.0 == kind) {
            (self.long, self.row, self.first) = (0, of_kind(kind).0, 0);
        }
    }
}

/// How many rows are above this one.
#[cfg(test)]
pub fn above(row: Row) -> usize {
    ROWS.iter().position(|&own| own == row).unwrap()
}

/// Go to a setting, as a person does by pressing Down and Up.
#[cfg(test)]
pub fn go(settings: &Settings, row: Row) -> impl Iterator<Item = u16> + use<> {
    let (now, then) = (settings.row, above(row));
    core::iter::repeat_n(if then < now { UP } else { DOWN }, now.abs_diff(then))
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
    Type(i8),
    /// The next kind of machine (+1) or the one before (-1).
    Device(i8),
    Power(i8),
    Lid(i8),
    /// Brighter (+1) or darker (-1).
    Bright(i8),
    Ease(Ease),
    /// Go to the page of Bluetooth's devices.
    Radio,
    /// WolfMonitor's page of devices.
    Plugged,
    /// The next size this screen offers (+1) or the one before (-1).
    Screen(usize, i8),
    /// The next wish of theirs (ADR-0627), and what opens a kind of files.
    Habits(Habits),
    Opens(usize, i8),
    /// Minutes east of UTC.
    Zone(i16),
    /// Run it in WolfTerminal.
    Do(Task),
    /// Something about the passphrase; most of it asks for that.
    Vault(Guard),
}

/// The file the desktop keeps its settings in, at the volume's root.
pub const FILE: &str = "settings.conf";
/// The most bytes that file holds when written here.
pub const FILE_BYTES: usize = 1536;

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

/// Written a piece at a time, each a word of its own.
struct Put<'a, F: FnMut(&[u8])>(&'a mut F);

impl<F: FnMut(&[u8])> Write for Put<'_, F> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.0(text.as_bytes());
        Ok(())
    }
}

/// So much free, of all there is.
fn share_of(put: &mut impl Write, (free, all): (u64, u64), unit: &str) -> core::fmt::Result {
    write!(put, "{free} / {all} ")?;
    put.write_str(unit)?;
    put.write_str(" free")
}

/// How much of it is taken.
fn used(room: Option<(u64, u64)>) -> Mark {
    room.filter(|&(_, all)| all != 0).map_or(Mark::None, |(free, all)| Mark::Meter((all.saturating_sub(free) * 100 / all) as u8))
}

/// Whether `text` has `sought` in it, large or small, and with the letters
/// Turkish has and English has not as those they look like.
fn has(text: &str, sought: &str) -> bool {
    fn alike(ch: char) -> char {
        match ch {
            'ı' | 'İ' | 'I' => 'i',
            'ş' | 'Ş' => 's',
            'ğ' | 'Ğ' => 'g',
            'ç' | 'Ç' => 'c',
            'ö' | 'Ö' => 'o',
            'ü' | 'Ü' => 'u',
            ch => ch.to_ascii_lowercase(),
        }
    }
    text.char_indices().any(|(at, _)| {
        let mut rest = text[at..].chars().map(alike);
        sought.chars().map(alike).all(|ch| rest.next() == Some(ch))
    })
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
    /// The first one shown, of those that could be.
    first: usize,
    /// What is looked for, and the settings that have it.
    sought: [u8; SOUGHT],
    long: usize,
    found: u128,
    /// What is known of the machine.
    pub known: Known,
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
    /// Their habits, and the clock's zone, when the window was drawn.
    pub habits: Habits,
    pub zone: i16,
    /// The next key is for this one of `habits::KEYS`.
    catching: Option<usize>,
}

impl Settings {
    pub const fn new() -> Self {
        Self { row: 0, first: 0, sought: [0; SOUGHT], long: 0, found: 0, known: Known { build: "", cpu: "", cpus: 0, memory: (0, 0), virtual_by: "", on_disk: false, room: None, disk: None, parts: [None; 2], battery: None, no_sleep: None, system: None }, sound: false, net: Net { off: false, state: NetNow::NoDevice, apps: [Access::Ask; NET_APPS.len()], rules: 0 }, radio: None, device: Decision { profile: Profile::Unknown, source: wolfos_model::device_profile::Source::Fallback }, panel: None, files: Kind::Open, tpm: false, habits: Habits::PLAIN, zone: 0, catching: None }
    }

    pub const fn selected(&self) -> Row {
        ROWS[self.row]
    }

    /// A key press, given the values in use. Releases change nothing.
    pub fn key(&mut self, usage: u16, down: bool, speed: u8, audio: Controls, ease: Ease) -> Change {
        if !down {
            return Change::None;
        }
        if let Some(n) = self.catching {
            // Left GUI itself may come first.
            if usage >= 0xe0 {
                return Change::None;
            }
            self.catching = None;
            let mut habits = self.habits;
            return if habits.assign(n, usage) { Change::Habits(habits) } else { Change::Selection };
        }
        let kind = kind_of(self.row);
        let row = match usage {
            BACKSPACE | ESCAPE if self.long != 0 => return Change::Selection,
            // Among what was found.
            UP | PAGE_UP | HOME if self.long != 0 => match usage {
                UP => self.listed().rev().find(|&row| row < self.row),
                PAGE_UP => self.listed().rev().filter(|&row| row < self.row).take(SHOWN).last(),
                _ => self.listed().next(),
            }.or(Some(self.row)),
            DOWN | PAGE_DOWN | END if self.long != 0 => match usage {
                DOWN => self.listed().find(|&row| row > self.row),
                PAGE_DOWN => self.listed().filter(|&row| row > self.row).take(SHOWN).last(),
                _ => self.listed().next_back(),
            }.or(Some(self.row)),
            // One after the other through all kinds, or a kind further.
            UP => Some(self.row.saturating_sub(1)),
            DOWN => Some(self.row + 1),
            PAGE_UP => Some(of_kind(kind.saturating_sub(1)).0),
            PAGE_DOWN => Some(of_kind((kind + 1).min(KINDS.len() - 1)).0),
            HOME => Some(0),
            END => Some(ROWS.len()),
            _ => None,
        };
        if let Some(row) = row {
            self.choose(row.min(ROWS.len() - 1));
            return Change::Selection;
        }
        let step: isize = match usage {
            LEFT => -1,
            RIGHT | ENTER | SPACE => 1,
            _ => return Change::None,
        };
        let habits = self.habits;
        match self.selected() {
            Row::Wall => Change::Ease(Ease { wall: ease.wall.step(step as i8), ..ease }),
            Row::Left => Change::Habits(Habits { left: !habits.left, ..habits }),
            Row::Paper => Change::Habits(Habits { paper: !habits.paper, ..habits }),
            Row::Pair => Change::Habits(Habits { pair: habits.pair(step as i8), ..habits }),
            Row::Foreign => Change::Habits(Habits { apart: !habits.apart, ..habits }),
            Row::Shade => Change::Habits(Habits { shade: habits.shade.step(step as i8), ..habits }),
            Row::Clock => Change::Habits(Habits { half: !habits.half, ..habits }),
            // By quarters of an hour, from one end to the other.
            Row::Zone => Change::Zone((self.zone / 15 * 15 + 15 * step as i16).clamp(-MAX_ZONE, MAX_ZONE)),
            Row::Opens(kind) => Change::Opens(kind, step as i8),
            Row::Key(key) => {
                self.catching = Some(key);
                Change::Selection
            }
            Row::Do(task) if self.why_not(task).is_none() => Change::Do(task),
            Row::Do(_) => Change::None,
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
            Row::Rules | Row::About(_) => Change::None,
            Row::Radio => Change::Radio,
            Row::Plugged => Change::Plugged,
            Row::Letters => Change::Letters(step as i8),
            Row::Type => Change::Type(step as i8),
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

    /// Why a task cannot be done on this machine.
    fn why_not(&self, task: Task) -> Option<&'static str> {
        match (task, self.known.system) {
            (Task::Update | Task::Back, None) => Some("WolfOS isn't installed on the disk of your files; disk install in WolfTerminal does it."),
            (Task::Back, Some(System { before: false, .. })) => Some("There is no version before: nothing was updated yet."),
            _ => None,
        }
    }

    fn choose(&mut self, row: usize) {
        self.catching = None;
        self.row = row;
        let at = self.listed().take_while(|&listed| listed < row).count();
        self.first = if self.long == 0 { 0 } else { self.first.clamp((at + 1).saturating_sub(SHOWN), at) };
    }

    /// The settings the list has: of the chosen one's kind, or what was found.
    fn listed(&self) -> impl DoubleEndedIterator<Item = usize> + use<> {
        let (from, to) = if self.long == 0 { of_kind(kind_of(self.row)) } else { (0, ROWS.len()) };
        let found = if self.long == 0 { u128::MAX } else { self.found };
        (from..to).filter(move |row| found & 1 << row != 0)
    }

    /// What is looked for.
    pub fn sought(&self) -> &str {
        core::str::from_utf8(&self.sought[..self.long]).unwrap_or("")
    }

    /// What a key wrote: letters are looked for in the settings' names and in
    /// what is said about them, in this language and in English. False if it
    /// is not about that: with nothing written yet a space changes a setting.
    pub fn write(&mut self, typed: &[u8], usage: u16, language: Language) -> bool {
        let before = self.long;
        if self.catching.is_some() {
            return false;
        }
        match usage {
            BACKSPACE => self.long = self.sought().char_indices().next_back().map_or(0, |(at, _)| at),
            ESCAPE => self.long = 0,
            _ => {
                let Ok(text) = core::str::from_utf8(typed) else { return false };
                if text.is_empty() || text.chars().any(char::is_control) || (self.long == 0 && text.starts_with(' ')) {
                    return false;
                }
                let Some(room) = self.sought.get_mut(self.long..self.long + text.len()) else { return true };
                room.copy_from_slice(text.as_bytes());
                self.long += text.len();
            }
        }
        if self.long == before {
            return false;
        }
        self.found = 0;
        if self.long != 0 {
            let sought = self.sought;
            let sought = core::str::from_utf8(&sought[..self.long]).unwrap_or("");
            for (n, row) in ROWS.iter().enumerate() {
                let kind = KINDS[kind_of(n)].0;
                let is = [row.name(), row.help(), kind].iter().any(|text| has(text, sought) || has(words::own(text, language), sought));
                self.found |= u128::from(is) << n;
            }
            if self.found != 0 && self.found & 1 << self.row == 0 {
                self.row = self.found.trailing_zeros() as usize;
            }
        }
        self.first = 0;
        self.choose(self.row);
        true
    }

    /// Give `each` the number and the name of the settings whose name has
    /// `sought` in it, in this language or in English, until it wants no more.
    pub fn find(sought: &str, language: Language, each: &mut dyn FnMut(u8, &'static str) -> bool) {
        for (n, name) in ROWS.iter().map(|row| row.name()).enumerate() {
            if (has(name, sought) || has(words::own(name, language), sought)) && !each(n as u8, name) {
                return;
            }
        }
    }

    #[cfg(test)]
    pub fn selected_name(&self) -> &'static str {
        self.selected().name()
    }

    /// Show setting `n` among those of its kind.
    pub fn show(&mut self, n: u8) {
        (self.long, self.first) = (0, 0);
        self.choose(usize::from(n).min(ROWS.len() - 1));
    }

    /// Whether the list has any setting.
    fn any(&self) -> bool {
        self.long == 0 || self.found != 0
    }

    /// The row of the window with the chosen setting.
    pub fn at(&self) -> usize {
        FIRST + self.listed().take_while(|&row| row < self.row).count().saturating_sub(self.first)
    }

    /// How many settings show now, and which kind they are of unless they were
    /// looked for.
    pub fn shows(&self) -> (usize, Option<usize>) {
        ((self.listed().count() - self.first).min(SHOWN), (self.long == 0).then(|| kind_of(self.row)))
    }

    /// A press at a place of the window: chooses what is there, and on what
    /// is chosen already gives the key that changes it, with `back` the other
    /// way. The rows that say how many more there are go on to those.
    pub fn click(&mut self, (row, col): (i32, i32), back: bool) -> Option<u16> {
        const LAST: usize = FIRST + SHOWN;
        let row = usize::try_from(row).ok()?;
        if (0..SIDE as i32).contains(&col) {
            if let Some(kind) = row.checked_sub(FIRST).filter(|&kind| kind < KINDS.len()) {
                (self.long, self.row, self.first) = (0, of_kind(kind).0, 0);
            }
            return None;
        }
        match row {
            1 if self.first > 0 => Some(PAGE_UP),
            LAST if self.first + SHOWN < self.listed().count() => Some(PAGE_DOWN),
            FIRST..LAST => {
                let chosen = self.listed().nth(self.first + row - FIRST)?;
                if chosen == self.row {
                    return Some(if back { LEFT } else { RIGHT });
                }
                self.choose(chosen);
                None
            }
            _ => None,
        }
    }

    /// The window's text for the current values, as terminal output. What is
    /// written after it is in the window's last row.
    pub fn text(&self, (layout, other): (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        fn to(row: usize, col: usize, out: &mut dyn FnMut(&[u8])) {
            let two = |n: usize| [b'0' + (n / 10) as u8, b'0' + (n % 10) as u8];
            [&b"\x1b["[..], &two(row + 1), b";", &two(col + 1), b"H"].into_iter().for_each(out);
        }
        out(b"\x1b[?25l\x1b[H\x1b[2J \x1b[1mWolfSettings\x1b[m");
        let (count, now) = self.shows();
        for (n, (name, ..)) in KINDS.iter().enumerate() {
            to(FIRST + n, 0, out);
            out(if now == Some(n) { b"   \x1b[1m" } else { b"   " });
            words::say(name.as_bytes(), setup.words, out);
            out(b"\x1b[m");
        }
        to(0, SIDE + 3, out);
        if self.long == 0 {
            words::say(b"Type to find a setting", setup.words, out);
        } else {
            out(self.sought().as_bytes());
            out(b"\x1b[7m \x1b[m");
        }
        let more = |arrow: &str, count: usize, out: &mut dyn FnMut(&[u8])| {
            if count > 0 {
                out(arrow.as_bytes());
                out(b" ");
                let count = digits(count as u16);
                out(&count[count.iter().take(2).take_while(|&&b| b == b'0').count()..]);
                words::say(b" more", setup.words, out);
            }
        };
        to(1, SIDE + 1, out);
        match now {
            _ if self.first > 0 => {
                out(b"  ");
                more("\u{2191}", self.first, out);
            }
            Some(kind) => {
                out(b"\x1b[1m");
                words::say(KINDS[kind].0.as_bytes(), setup.words, out);
                out(b"\x1b[m");
            }
            None if !self.any() => words::say(b"nothing found", setup.words, out),
            None => {}
        }
        for (n, row) in self.listed().skip(self.first).take(SHOWN).enumerate() {
            to(FIRST + n, SIDE, out);
            self.row(&ROWS[row], row == self.row, (layout, other), speed, audio, setup, screens, out);
        }
        to(FIRST + SHOWN, SIDE + 3, out);
        more("\u{2193}", self.listed().count() - self.first - count, out);
        if self.any() {
            let mut help = words::own(self.said(ROWS[self.row], setup, screens), setup.words);
            for n in 0..2 {
                let room = COLS - SIDE - 2;
                let mut end = help.char_indices().nth(room).map_or(help.len(), |(at, _)| at);
                if end < help.len() {
                    end = help[..end].rfind(' ').unwrap_or(end);
                }
                to(HELP + n, SIDE + 1, out);
                out(help[..end].as_bytes());
                help = help[end..].trim_start();
            }
        }
        to(HEIGHT - 2, SIDE + 1, out);
        words::say(b"Up/Down choose, Left/Right change", setup.words, out);
        to(HEIGHT - 1, SIDE, out);
    }

    /// What is said about a setting: what it does, or why it does nothing on
    /// this machine.
    fn said(&self, row: Row, setup: Setup, screens: [Info; SCREENS]) -> &'static str {
        match row {
            Row::About(About::Disk | About::Part(_)) if !self.known.on_disk => "Your files are only in memory now, on no disk.",
            Row::About(About::Part(_)) if self.known.parts == [None; 2] => "The disk has no partitions: your files have all of it.",
            Row::Volume | Row::Mute | Row::About(About::Audio | About::Microphone) if !self.sound => "No sound device WolfOS has a driver for was found, so nothing is heard.",
            Row::Bright if self.panel.is_none() => "This machine offers no way to set its screen's brightness that WolfOS knows.",
            Row::Network if self.net.state == NetNow::NoDevice => "No network adapter WolfOS has a driver for was found.",
            Row::Network if self.net.state == NetNow::NoLink => "The adapter works, but no cable is plugged in.",
            Row::Radio if self.radio.is_none() => "No Bluetooth adapter WolfOS has a driver for was found.",
            Row::Second | Row::SecondScale | Row::Turn(1) | Row::Place | Row::Primary | Row::Apart if screens[1].size.is_none() && screens[1].offered == 0 => "There is no second screen now. This is kept for when there is one.",
            Row::Screen if screens[0].offered == 0 => "This screen has one size; WolfOS cannot set another on it.",
            Row::Vault(Guard::Chip) if !self.tpm => "No TPM WolfOS can use was found.",
            Row::Vault(Guard::Files) if !self.known.on_disk => "The files are only in memory now, so there is nothing to seal.",
            Row::Vault(Guard::Recovery | Guard::Locks) if setup.vault.is_none() => "First choose a passphrase.",
            Row::About(About::Battery) if self.known.battery.is_none() => "The firmware tells of no battery.",
            Row::About(About::System) if self.known.system.is_none() => "WolfOS isn't installed on the disk of your files; disk install in WolfTerminal does it.",
            Row::Do(task) if let Some(why) = self.why_not(task) => why,
            _ => row.help(),
        }
    }

    /// All of them, for whoever hears them.
    pub fn all(&self, names: (&[u8], &[u8]), speed: u8, audio: Controls, setup: Setup, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        self.rows(0..ROWS.len(), names, speed, audio, setup, screens, out);
    }

    /// The setting in row `n` of the window, if there is one.
    pub fn seen(&self, n: usize) -> Option<Row> {
        let n = n.checked_sub(FIRST).filter(|&n| n < SHOWN)?;
        self.listed().nth(self.first + n).map(|row| ROWS[row])
    }

    /// What a setting is drawn with besides its text (ADR-0620): a sign for
    /// what it is about, and a switch or a slider for its value.
    pub fn shown(&self, row: Row, audio: Controls, setup: Setup) -> marks::Row {
        let ease = setup.ease;
        let sign = match row {
            Row::Words | Row::Layout | Row::Other | Row::Sticky | Row::Slow | Row::Bounce | Row::Board | Row::Keys | Row::Key(_) => Icon::Keyboard,
            Row::Volume | Row::Voice | Row::Rate | Row::Loud | Row::Reader => Icon::Sound,
            Row::Mute => Icon::Silent,
            Row::Scale | Row::SecondScale | Row::Turn(_) | Row::Place | Row::Primary | Row::Screen | Row::Second | Row::Bright => Icon::Screen,
            Row::Wall | Row::Opens(0) => Icon::Picture,
            Row::Opens(1) => Icon::Music,
            Row::Opens(2) => Icon::Text,
            Row::Opens(_) => Icon::Network,
            Row::Do(Task::Store) => Icon::Store,
            Row::Do(Task::Packages | Task::Check) => Icon::Archive,
            Row::Do(Task::People) => Icon::Person,
            Row::Do(Task::SignOut) => Icon::Leave,
            Row::Do(Task::Update | Task::Back) => Icon::Restart,
            Row::Zone | Row::Clock | Row::Do(Task::Date) => Icon::Bell,
            Row::About(About::System | About::Before) => Icon::Wolf,
            Row::Quiet | Row::Alert => Icon::Bell,
            Row::Letters | Row::Type | Row::Shade | Row::Edges => Icon::Text,
            Row::Colours | Row::Accent | Row::Foreign | Row::Effects | Row::Contrast | Row::Filter | Row::Ink => Icon::Colours,
            Row::Network | Row::App(_) | Row::Rules | Row::Radio | Row::About(About::Wifi) => Icon::Network,
            Row::Plugged => Icon::Monitor,
            Row::Vault(_) => Icon::Shield,
            Row::Magnifier | Row::Look => Icon::Search,
            Row::Power | Row::Lid => Icon::Power,
            Row::Apart | Row::Keep => Icon::Program,
            Row::Device | Row::About(About::Processor | About::Memory | About::Machine) => Icon::Monitor,
            Row::About(About::Rate) => Icon::Screen,
            Row::About(About::Audio | About::Microphone) => Icon::Sound,
            Row::About(About::Place | About::Room | About::Disk | About::Part(_)) => Icon::Archive,
            Row::About(About::Battery | About::Sleep) => Icon::Power,
            Row::About(About::Version) => Icon::Wolf,
            Row::Speed | Row::Pointer | Row::Motion | Row::Left | Row::Paper | Row::Pair => Icon::Settings,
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
            Row::About(About::Room) => used(self.known.room),
            Row::About(About::Memory) => used((self.known.memory.1 != 0).then_some(self.known.memory)),
            Row::About(About::Battery) => self.known.battery.map_or(Mark::None, |(percent, _)| Mark::Meter(percent)),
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
        // Its value begins in the same column in every language.
        let (name, by) = (row.name().as_bytes(), if matches!(row, Row::App(_)) { 2 } else { 0 });
        let mut line = [b' '; 24];
        line[by..by + name.len()].copy_from_slice(name);
        out(&line[..(by + name.len() + 1).max(17)]);
        match row {
            Row::Words => {
                out(setup.words.name().as_bytes());
            }
            Row::Layout => {
                out(layout);
            }
            Row::Other => {
                out(other);
            }
            Row::Speed => {
                out(&[b'0' + speed, b'x']);
            }
            Row::Volume => {
                let value = digits(audio.volume().into());
                let start = if audio.volume() < 10 { 2 } else if audio.volume() < 100 { 1 } else { 0 };
                out(&value[start..]);
                out(b"%");
            }
            Row::Mute => {
                out(if audio.muted() { b"On" } else { b"Off" });
            }
            Row::Scale | Row::SecondScale => {
                let second = usize::from(*row == Row::SecondScale);
                share(setup.scales[second], out);
            }
            Row::Turn(screen) => {
                out(setup.turns[*screen].name().as_bytes());
                out(b" degrees");
            }
            Row::Place => {
                out(setup.place.name().as_bytes());
            }
            Row::Primary => {
                out(&[b'1' + setup.primary]);
            }
            Row::Apart => {
                out(if setup.apart { b"Each screen's" } else { b"All screens" });
            }
            Row::Keep => {
                out(if setup.keep { b"As left" } else { b"As ever" });
            }
            Row::Quiet => {
                out(if setup.quiet { b"On" } else { b"Off" });
            }
            Row::Letters => {
                share(setup.letters, out);
            }
            Row::Type => {
                share(setup.typed, out);
            }
            Row::Colours => {
                out(if setup.ease.light { b"Light" } else { b"Dark" });
            }
            Row::Accent => {
                out(match setup.ease.accent {
                    Accent::Amber => b"Amber",
                    Accent::Frost => b"Frost",
                    Accent::Pine => b"Pine",
                    Accent::Dusk => b"Dusk",
                    Accent::Berry => b"Berry",
                    Accent::Stone => b"Stone",
                });
            }
            Row::Wall => {
                out(match setup.ease.wall {
                    Wall::Mountains => b"Mountains",
                    Wall::Dawn => b"Dawn",
                    Wall::Forest => b"Forest",
                    Wall::Sea => b"Sea",
                    Wall::Plain => b"One colour",
                });
            }
            Row::Left => out(if setup.habits.left { b"Right" } else { b"Left" }),
            Row::Paper => out(if setup.habits.paper { b"Moves the page" } else { b"Moves the bar" }),
            Row::Foreign => out(if setup.habits.apart { b"Their own" } else { b"Like WolfOS" }),
            Row::Shade => out(setup.habits.shade.name().as_bytes()),
            Row::Plugged => out(b"WolfMonitor shows them"),
            Row::Pair => {
                out(&digits(setup.habits.pair));
                out(b" ms");
            }
            Row::Clock => out(if setup.habits.half { b"12 hours" } else { b"24 hours" }),
            Row::Zone => out(&zone_text(self.zone)),
            Row::Opens(kind) => {
                let chosen = setup.habits.opens[*kind];
                out(if chosen == Opener::OWN { OPENS[*kind].1[0].as_bytes() } else { chosen.name().as_bytes() });
            }
            Row::Key(key) => match setup.habits.keys[*key] {
                _ if self.catching == Some(*key) => out(b"Press a letter"),
                0 => out(b"None"),
                letter => {
                    out(b"GUI+");
                    out(&[letter.to_ascii_uppercase()]);
                }
            },
            Row::Do(task) => out(match task {
                _ if self.why_not(*task).is_some() => b"Not possible",
                Task::Store => b"Open",
                Task::Packages | Task::People | Task::Date => b"Show",
                _ => b"Start",
            }),
            Row::Effects => {
                out(if setup.ease.plain { b"None, for speed" } else { b"Shadows and glass" });
            }
            Row::Contrast => {
                out(if setup.ease.contrast { b"On" } else { b"Off" });
            }
            Row::Sticky => {
                out(if setup.ease.sticky { b"On" } else { b"Off" });
            }
            Row::Pointer => {
                share(setup.ease.pointer, out);
            }
            Row::Slow | Row::Bounce => {
                let ms = if *row == Row::Slow { setup.ease.slow } else { setup.ease.bounce };
                if ms == 0 {
                    out(b"Off");
                } else {
                    out(&digits(ms));
                    out(b" ms");
                }
            }
            Row::Ink => {
                out(setup.ease.ink.name().as_bytes());
            }
            Row::Filter => {
                out(match setup.ease.filter {
                    Filter::Plain => b"Off",
                    Filter::Red => b"For red-blind eyes",
                    Filter::Green => b"For green-blind eyes",
                    Filter::Blue => b"For blue-blind eyes",
                    Filter::Grey => b"Greys only",
                });
            }
            Row::Motion => {
                out(if setup.ease.calm { b"Off" } else { b"On" });
            }
            Row::Edges => {
                out(match setup.ease.edges {
                    Edges::Grey => b"Whole pixels",
                    Edges::Rgb => b"Stripes, red first",
                    Edges::Bgr => b"Stripes, blue first",
                });
            }
            Row::Alert => {
                out(match setup.ease.alert {
                    Alert::Line => b"Nothing",
                    Alert::Flash => b"Light up the edge",
                    Alert::Sound => b"Make a sound",
                    Alert::Both => b"Light up and sound",
                });
            }
            Row::Magnifier => {
                if setup.ease.zoom == ZOOMS[0] { out(b"Off") } else { share(setup.ease.zoom, out) }
            }
            Row::Look => {
                out(setup.ease.look.name().as_bytes());
            }
            Row::Voice => {
                out(setup.ease.language.name().as_bytes());
            }
            Row::Rate => {
                share(setup.ease.rate, out);
            }
            Row::Loud => {
                let loud = u16::from(setup.ease.loud);
                out(&digits(loud)[usize::from(loud < 100) + usize::from(loud < 10)..]);
                out(b"%");
            }
            Row::Reader => {
                out(if setup.ease.reader { b"On" } else { b"Off" });
            }
            Row::Keys => {
                out(if setup.ease.keys { b"On" } else { b"Off" });
            }
            Row::Board => {
                out(match setup.ease.board {
                    Show::Auto => b"By touch",
                    Show::On => b"On",
                    Show::Off => b"Off",
                });
            }
            Row::Network => {
                out(match (self.net.off, self.net.state) {
                    (true, _) => b"Off",
                    (_, NetNow::NoDevice) => b"On (no device)",
                    (_, NetNow::NoLink) => b"On (no cable)",
                    (_, NetNow::NoAddress) => b"On (no address)",
                    (_, NetNow::Connected) => b"On (connected)",
                });
            }
            Row::App(app) => {
                out(match self.net.apps[*app] {
                    Access::Ask => b"Asks",
                    Access::Allow => b"Allowed",
                    Access::Serve => b"Serves network",
                    Access::ServeAll => b"Serves everybody",
                    Access::Block => b"Blocked",
                });
            }
            Row::Rules => {
                let rules = self.net.rules as u16;
                out(&digits(rules)[usize::from(rules < 10) + 1..]);
            }
            Row::Radio => {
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
                match self.panel {
                    Some(percent) => share(percent.into(), out),
                    None => out(b"Not adjustable"),
                }
            }
            Row::Power => {
                out(setup.power.name().as_bytes());
            }
            Row::Lid => {
                out(setup.lid.name().as_bytes());
            }
            Row::Vault(guard) => {
                let vault = setup.vault.as_ref();
                let yes = |is: bool, one: &'static [u8]| if is { one } else { b"None" };
                let value: &[u8] = match guard {
                    Guard::Passphrase => yes(vault.is_some(), b"Set"),
                    Guard::Recovery => yes(vault.is_some_and(|vault| vault.spare), b"There is one"),
                    Guard::Chip => match vault {
                        Some(vault) if vault.chip => b"A part of it",
                        _ if self.tpm => b"No",
                        _ => b"No TPM",
                    },
                    Guard::Files => match self.files {
                        Kind::Open => b"Not sealed",
                        Kind::Locked => b"Locked",
                        Kind::Sealed | Kind::Erasing(_) => b"Sealed",
                        Kind::Turning { opening: false, .. } => b"Being sealed",
                        Kind::Turning { opening: true, .. } => b"Being opened",
                    },
                    Guard::Locks => if vault.is_some() && !setup.patient { b"On" } else { b"Off" },
                };
                out(value);
            }
            Row::About(about) => {
                let known = &self.known;
                let mut put = Put(out);
                let _ = match about {
                    About::Rate => put.write_str("The screen's own"),
                    About::Audio => put.write_str(if self.sound { "WolfAudio" } else { "None" }),
                    About::Microphone => put.write_str(if self.sound { "Only when allowed" } else { "None" }),
                    About::Wifi => put.write_str("No driver yet"),
                    About::Disk => match known.disk {
                        Some(kib) => write!(put, "{} MiB", kib / 1024),
                        None => put.write_str("None"),
                    },
                    About::Part(n) => match known.parts[*n] {
                        Some((part, kib)) => put.write_str(match part {
                            Part::Start => "Starts WolfOS",
                            Part::Files => "Files",
                            Part::Other => "Something else",
                        }).and_then(|()| write!(put, ", {} MiB", kib / 1024)),
                        None => put.write_str("None"),
                    },
                    About::Place => put.write_str(if known.on_disk { "A disk" } else { "Memory only" }),
                    About::Room => match known.room {
                        Some((free, all)) if all >= 100_000 => share_of(&mut put, (free / 1024, all / 1024), "MiB"),
                        Some(room) => share_of(&mut put, room, "KiB"),
                        None => put.write_str("Unknown"),
                    },
                    About::Memory => share_of(&mut put, known.memory, "MiB"),
                    About::Battery => match known.battery {
                        Some((percent, charging)) => write!(put, "{percent}%").and_then(|()| if charging { put.write_str(" (charging)") } else { Ok(()) }),
                        None => put.write_str("None"),
                    },
                    About::Sleep => put.write_str(if known.no_sleep.is_none() { "Possible" } else { "Not possible" }),
                    About::System => match known.system {
                        None => put.write_str("Not installed"),
                        Some(System { trial: true, .. }) => put.write_str("On trial"),
                        Some(system) => put.write_str(if system.starts == 0 { "First place" } else { "Second place" }),
                    },
                    About::Before => match known.system {
                        Some(System { gave_up: true, .. }) => put.write_str("Did not start"),
                        Some(System { before: true, .. }) => put.write_str("Kept"),
                        _ => put.write_str("None"),
                    },
                    About::Version => write!(put, "{:.12}", known.build),
                    About::Processor => write!(put, "{} x {:.18}", known.cpus, known.cpu.trim()),
                    About::Machine => match known.virtual_by {
                        "" | "none" => put.write_str(self.device.profile.name()),
                        by => put.write_str("Virtual: ").and_then(|()| put.write_str(by)),
                    },
                };
            }
            Row::Screen | Row::Second => {
                let second = *row == Row::Second;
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

    /// The window as it is read, without what is beside the settings.
    pub fn screen(s: &Settings, setup: Setup, screens: [Info; SCREENS]) -> Vec<String> {
        let mut bytes = Vec::new();
        s.text((b"US", b"Greek"), 1, Controls::new(), setup, screens, &mut |b: &[u8]| bytes.extend_from_slice(b));
        let mut cells = std::vec![std::vec![' '; COLS]; HEIGHT];
        let (mut row, mut col) = (0, 0);
        for (n, part) in std::str::from_utf8(&bytes).unwrap().split("\x1b[").enumerate() {
            let skip = if n == 0 { 0 } else { part.find(|ch: char| ch.is_ascii_alphabetic()).unwrap() + 1 };
            if part[..skip].ends_with('H') {
                (row, col) = part[..skip - 1].split_once(';').map_or((0, 0), |(row, col)| (row.parse::<usize>().unwrap() - 1, col.parse::<usize>().unwrap() - 1));
            }
            for ch in part[skip..].chars().filter(|ch| !matches!(ch, '\r' | '\n')) {
                assert!(!ch.is_control());
                cells[row][col] = ch;
                col += 1;
            }
        }
        cells.into_iter().map(|row| row.into_iter().collect()).collect()
    }

    pub fn to(s: &mut Settings, row: Row) {
        for key in go(s, row).collect::<Vec<_>>() {
            assert_eq!(s.key(key, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
        }
        assert_eq!(s.selected(), row);
    }

    #[test]
    fn a_press_chooses_and_a_second_changes() {
        let mut s = Settings::new();
        let right = SIDE as i32 + 4;
        // The field, and the name of what is shown; then the rows.
        assert_eq!((s.click((0, right), false), s.click((1, right), false), s.click((-3, right), false), s.row), (None, None, None, 0));
        assert_eq!((s.click((3, right), false), s.selected()), (None, Row::Speed));
        assert_eq!((s.click((3, right), false), s.click((3, right), true)), (Some(RIGHT), Some(LEFT)));
        // Below the last there is nothing.
        assert_eq!((s.click((12, right), false), s.click((FIRST as i32 + SHOWN as i32, right), false), s.selected()), (None, None, Row::Speed));
        // At the left another kind.
        assert_eq!((s.click((FIRST as i32 + 4, 5), false), s.selected()), (None, Row::Network));
        assert_eq!((s.click((FIRST as i32 + KINDS.len() as i32, 5), false), s.selected()), (None, Row::Network));
        // Where more was found than there is room for, the rest.
        for key in b"e" { assert!(s.write(&[*key], 0, Language::English)); }
        assert!(s.listed().count() > SHOWN);
        s.key(HOME, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!((s.click((1, right), false), s.click(((FIRST + SHOWN) as i32, right), false)), (None, Some(PAGE_DOWN)));
        s.key(PAGE_DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert!(s.first > 0);
        assert_eq!(s.click((1, right), false), Some(PAGE_UP));
        assert_eq!((s.click((FIRST as i32, right), false), s.listed().nth(s.first)), (None, Some(s.row)));
        assert_eq!(s.click((99, right), false), None);
    }

    #[test]
    fn every_setting_is_of_one_kind_and_says_what_it_is_for() {
        for (n, row) in ROWS.iter().enumerate() {
            assert!(!ROWS[..n].contains(row), "{row:?}");
            assert!(!row.name().is_empty() && row.help().ends_with(['.', '0', 't']), "{row:?}");
            let kind = KINDS[kind_of(n)];
            assert!((of_kind(kind_of(n)).0..of_kind(kind_of(n)).1).contains(&n) && kind.2 <= SHOWN, "{row:?}");
        }
        // In every language names fit before the values and what is said fits
        // its two rows, whichever row is chosen.
        for words in Language::ALL {
            let mut s = Settings::new();
            for row in ROWS {
                to(&mut s, row);
                let shown = screen(&s, Setup { words, ..Setup::PLAIN }, [Info::default(); SCREENS]);
                let said = words::own(s.said(row, Setup::PLAIN, [Info::default(); SCREENS]), words);
                let two = [HELP, HELP + 1].map(|n| shown[n].chars().skip(SIDE).collect::<String>().trim().to_string()).join(" ");
                assert_eq!(two.trim(), said, "{row:?} {words:?}");
                assert!(words == Language::English || said != s.said(row, Setup::PLAIN, [Info::default(); SCREENS]), "{row:?} has no {words:?}");
                let at = &shown[s.at()];
                assert!(at.chars().skip(SIDE).collect::<String>().starts_with(" > "), "{at}");
                let name = words::own(row.name(), words);
                assert!(at.contains(name), "{at}");
                let before = at.chars().skip(SIDE + 20).collect::<String>();
                assert!(matches!(row, Row::Primary | Row::About(About::Version)) || !before.starts_with(' '), "{row:?} {words:?}: {at}");
                assert!(at.chars().last() == Some(' '), "{at}");
                for (n, (kind, ..)) in KINDS.iter().enumerate() {
                    assert!(shown[FIRST + n].starts_with(&format!("   {} ", words::own(kind, words))), "{}", shown[FIRST + n]);
                }
            }
        }
    }

    #[test]
    fn settings_are_found_by_a_part_of_their_name_in_either_language() {
        let mut s = Settings::new();
        let find = |s: &mut Settings, text: &str, language| {
            s.write(b"", ESCAPE, language);
            for ch in text.chars() {
                assert!(s.write(ch.to_string().as_bytes(), 0, language), "{text}");
            }
            s.listed().map(|row| ROWS[row]).collect::<Vec<_>>()
        };
        assert_eq!(find(&mut s, "MAGNIFIER s", Language::English), [Row::Look]);
        assert_eq!(s.selected(), Row::Look, "what was found is chosen");
        assert_eq!(find(&mut s, "parlaklik", Language::Turkish)[0], Row::Bright, "with the letters any keyboard has");
        assert!(find(&mut s, "ışık", Language::Turkish).is_empty());
        let shown = screen(&s, Setup { words: Language::Turkish, ..Setup::PLAIN }, [Info::default(); SCREENS]);
        assert!(shown[0].contains("ışık") && shown[1].contains("bir şey bulunamadı"), "{shown:?}");
        // Nothing is changed then, and the last letter can be taken back.
        assert_eq!(find(&mut s, "accent", Language::English), [Row::Accent]);
        assert!(s.write(b" ", SPACE, Language::English) && !s.write(b"\x1b[C", RIGHT, Language::English));
        assert!(s.write(b"\x7f", BACKSPACE, Language::English));
        assert_eq!(s.sought(), "accent");
        assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), Change::Ease(Ease { accent: Ease::PLAIN.accent.step(1), ..Ease::PLAIN }));
        // Up and Down go through what was found; without a word through all.
        find(&mut s, "network", Language::English);
        for key in [HOME, DOWN, DOWN, END, UP, PAGE_UP, PAGE_DOWN] {
            s.key(key, true, 1, Controls::new(), Ease::PLAIN);
            assert!(s.listed().any(|row| row == s.row) && s.seen(s.at()) == Some(s.selected()));
        }
        assert!(s.write(b"\x1b", ESCAPE, Language::English) && s.sought().is_empty() && !s.write(b"\x1b", ESCAPE, Language::English));
        assert!(!s.write(b" ", SPACE, Language::English), "a space changes the chosen one");
        // A longer word than there is room for stays as it is.
        for _ in 0..SOUGHT + 5 { assert!(s.write(b"x", 0, Language::English)); }
        assert_eq!(s.sought().len(), SOUGHT);
        assert!(s.listed().next().is_none() && s.click((FIRST as i32, 30), false).is_none());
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
        for want in [Row::Speed, Row::Other, Row::Pointer, Row::Ink, Row::Left, Row::Paper, Row::Pair, Row::Key(0)] {
            assert_eq!(s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
            assert_eq!(s.selected(), want, "from one kind into the next");
        }
        // Page goes to the first of another kind.
        for (key, want) in [(PAGE_DOWN, Row::Scale), (PAGE_DOWN, Row::Volume), (PAGE_UP, Row::Scale), (PAGE_UP, Row::Key(0)), (PAGE_UP, Row::Layout), (PAGE_UP, Row::Layout)] {
            s.key(key, true, 1, Controls::new(), Ease::PLAIN);
            assert_eq!(s.selected(), want);
        }
        s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!((s.selected(), s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN)), (Row::Speed, Change::Speed(2)));
        // The last row is where Down ends.
        for _ in above(Row::Speed)..ROWS.len() { s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN); }
        assert_eq!((s.selected(), s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN)), (Row::About(About::Machine), Change::None));
        to(&mut s, Row::Second);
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
        to(&mut s, Row::Speed);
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
        to(&mut s, Row::Speed);
        let t = text(&s, b"US", 2);
        assert!(t.contains("   Keyboard layout  US\r\n"));
        assert!(t.contains("\x1b[7m> Pointer speed    2x \x1b[m"));
        // It starts by clearing the window, so a redraw replaces it.
        assert!(t.starts_with("\x1b[?25l\x1b[H\x1b[2J"));
    }

    #[test]
    fn a_shortcut_gets_the_letter_that_is_pressed_next() {
        let mut s = Settings::new();
        to(&mut s, Row::Key(3));
        let key = |s: &mut Settings, usage| s.key(usage, true, 1, Controls::new(), Ease::PLAIN);
        assert_eq!(key(&mut s, ENTER), Change::Selection);
        assert!(text(&s, b"US", 1).contains("> Lock             Press a letter"));
        // Left GUI may come first, and the letter is not looked for.
        assert_eq!((key(&mut s, 0xe3), s.write(b"m", 0x10, Language::English)), (Change::None, false));
        assert_eq!(key(&mut s, 0x10), Change::Habits(Habits { keys: *b"nvtmryp", ..Habits::PLAIN }));
        assert_eq!(key(&mut s, 0x10), Change::None);
        // Another key, or another place, leaves it as it was.
        for other in [ESCAPE, DOWN] {
            key(&mut s, ENTER);
            assert_eq!((key(&mut s, other), s.selected(), key(&mut s, 0x10)), (Change::Selection, Row::Key(3), Change::None));
        }
    }

    #[test]
    fn what_cannot_be_done_with_the_system_says_why() {
        let mut s = Settings::new();
        let said = |s: &Settings, task| (s.why_not(task).is_none(), screen(s, Setup::PLAIN, [Info::default(); SCREENS])[HELP].contains(if s.known.system.is_none() { "WolfOS isn't installed" } else { "no version before" }));
        to(&mut s, Row::Do(Task::Back));
        assert_eq!(said(&s, Task::Back), (false, true));
        s.known.system = Some(System::default());
        assert_eq!((said(&s, Task::Back), s.why_not(Task::Update)), ((false, true), None));
        s.known.system = Some(System { starts: 1, before: true, ..System::default() });
        assert_eq!(s.key(ENTER, true, 1, Controls::new(), Ease::PLAIN), Change::Do(Task::Back));
        let t = text(&s, b"US", 1);
        assert!(t.contains("WolfOS on disk   Second place") && t.contains("Version before   Kept"), "{t}");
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
        to(&mut s, Row::Scale);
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
    use super::tests::{layouts, screen, to};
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
        to(&mut state, Row::Volume);
        assert_eq!(state.key(LEFT, true, 1, audio, Ease::PLAIN), Change::Volume(30));
        audio.set_volume(0);
        assert_eq!(state.key(LEFT, true, 1, audio, Ease::PLAIN), Change::Volume(0));
        state.key(DOWN, true, 1, audio, Ease::PLAIN);
        assert_eq!(state.key(RIGHT, true, 1, audio, Ease::PLAIN), Change::Mute(false));
    }

    #[test]
    fn the_window_goes_along_with_the_chosen_row() {
        let mut s = Settings::new();
        let none = [Info::default(); SCREENS];
        for key in [DOWN; ROWS.len() - 1].into_iter().chain([UP; ROWS.len() - 1]).chain([END, HOME, PAGE_DOWN, PAGE_DOWN, PAGE_UP, PAGE_UP]) {
            assert_eq!(s.key(key, true, 1, Controls::new(), Ease::PLAIN), Change::Selection);
            let shown = screen(&s, Setup::PLAIN, none);
            let chosen: Vec<_> = (0..HEIGHT).filter(|&n| shown[n].contains(" > ")).collect();
            assert_eq!((chosen, s.seen(s.at())), (std::vec![s.at()], Some(s.selected())), "{shown:?}");
            assert!(shown[1].contains(KINDS[kind_of(s.row)].0));
        }
        // What is found goes along too, and says how much more there is.
        s.write(b"e", 0, Language::English);
        s.key(HOME, true, 1, Controls::new(), Ease::PLAIN);
        let rest = s.listed().count() - SHOWN;
        assert!(screen(&s, Setup::PLAIN, none)[FIRST + SHOWN].contains(&format!("\u{2193} {rest} more")));
        for _ in 0..s.listed().count() {
            s.key(DOWN, true, 1, Controls::new(), Ease::PLAIN);
            assert_eq!(s.seen(s.at()), Some(s.selected()));
        }
        assert!(screen(&s, Setup::PLAIN, none)[1].contains(&format!("\u{2191} {rest} more")));
        s.write(b"", ESCAPE, Language::English);
        // What the machine has not is said, and never made up.
        to(&mut s, Row::About(About::Audio));
        let all = |s: &Settings| screen(s, Setup::PLAIN, none).join("\n");
        assert!(all(&s).contains("> Sound device     None") && all(&s).contains("No sound device"));
        s.sound = true;
        assert!(all(&s).contains("> Sound device     WolfAudio") && !all(&s).contains("No sound device"));
        to(&mut s, Row::About(About::Battery));
        assert!(all(&s).contains("> Battery          None") && all(&s).contains("no battery"));
        s.known = Known { build: "0123456789abcdef", cpu: "A processor whose name is long enough to be cut", cpus: 4, memory: (700, 904), virtual_by: "KVM", on_disk: true, room: Some((3000, 4096)), disk: None, parts: [None; 2], battery: Some((57, true)), no_sleep: Some("no plan"), system: None };
        assert!(all(&s).contains("> Battery          57% (charging)") && all(&s).contains("Sleep            Not possible"));
        to(&mut s, Row::About(About::Memory));
        for row in ["WolfOS build     0123456789ab ", "Processors       4 x A processor whose ", "Memory           700 / 904 MiB free", "Machine          Virtual: KVM"] {
            assert!(all(&s).contains(row), "{row}: {}", all(&s));
        }
        to(&mut s, Row::About(About::Room));
        assert!(all(&s).contains("Files are on     A disk") && all(&s).contains("Room for files   3000 / 4096 KiB free"));
        assert_eq!(s.shown(Row::About(About::Room), Controls::new(), Setup::PLAIN).mark, Mark::Meter(26));
    }

    #[test]
    fn a_time_zone_is_kept_and_the_longest_file_fits() {
        let app = |name| Opener::new(name, true).unwrap();
        let habits = Habits { left: true, paper: true, pair: 900, half: true, apart: true, shade: Shade::Green, opens: [app("a-program-of-24-letters1"), app("a-program-of-24-letters2"), app("a-program-of-24-letters3"), app("a-program-of-24-letters4")], keys: *b"abcdefg" };
        let all = Setup { habits, words: Language::English, scales: [400, 300], turns: [Turn::ThreeQuarters, Turn::Half], place: Place::Mirror, primary: 1, apart: true, keep: true, quiet: true, letters: 200, typed: 250, device: Some(Profile::Workstation), power: wolfos_model::power_policy::Profile::Performance, lid: wolfos_model::power_policy::Lid::Nothing, bright: 100, exposed: true, vault: Some(wolfos_model::vault::Record { cost: wolfos_model::argon2id::Cost { blocks: 65536, passes: 3 }, salt: [255; 16], public: [255; 32], chip: false, spare: true }), patient: true, off_bar: 31, known: true, ease: Ease { light: true, wall: Wall::Forest, accent: Accent::Berry, plain: true, contrast: true, sticky: true, pointer: 150, zoom: 800, look: Look::Strip, reader: true, language: Language::Turkish, rate: 400, loud: 90, keys: true, slow: 900, bounce: 900, ink: wolfos_model::comfort::Ink::Yellow, filter: Filter::Green, alert: Alert::Flash, calm: true, edges: Edges::Bgr, board: Show::Auto.next(-1) } };
        let mut out = [0u8; FILE_BYTES];
        let n = store((KeyLayout::TurkishQ, KeyLayout::find(b"us-intl").unwrap()), 3, Controls::new(), all, -570, [Some(Some((7680, 4320))); 2], &mut out);
        assert_eq!(&out[..n], b"layout=tr-q\nspeed=3\nvolume=100\nmuted=0\nscale=400\nscale2=300\nturn=270\nturn2=180\nsecond=mirror\nprimary=2\ntext=200\ntype=250\ntheme=light\ncontrast=1\nsticky=1\nreader=1\nmousekeys=1\napart=1\nwindows=kept\nquiet=1\nmotion=0\neffects=0\nknown=1\noffbar=031\npointer=150\nmagnify=800\nvoicespeed=400\nvoicevolume=090\nslowkeys=900\nbouncekeys=900\nvoice=tr\nmagnifier=strip\npointercolour=yellow\ncolourfilter=green\nletteredges=bgr\nalerts=flash\nscreenkeys=off\naccent=berry\nwallpaper=forest\nbuttons=left\nwheel=paper\nclock=12\nprograms=own\ndoubleclick=900\nopen-picture=apps/a-program-of-24-letters1\nopen-sound=apps/a-program-of-24-letters2\nopen-text=apps/a-program-of-24-letters3\nopen-page=apps/a-program-of-24-letters4\nterminal=green\nguikeys=abcdefg\nbrightness=100\ndevice=workstation\nvault=030000010003ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\nautolock=0\nlanguage=en\npower=performance\nlid=nothing\nhibernation=unprotected\nzone=-09:30\nother=us-intl\nscreen=7680x4320\nscreen2=7680x4320\n");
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
        for part in ["Ayar aramak için yazın", "Klavye ve imleç", "Erişilebilirlik", "Tuşların ne yazdığı. Hemen geçerli olur.", "Yukarı/Aşağı seç, Sol/Sağ değiştir"] {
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
        let setup = Setup { habits: Habits { left: true, paper: true, pair: 700, half: true, ..Habits::PLAIN }, words: Language::English, scales: [100, 75], turns: [Turn::None, Turn::Quarter], place: Place::Left, primary: 1, apart: true, keep: true, quiet: true, letters: 150, typed: 175, device: Some(Profile::TwoInOne), power: wolfos_model::power_policy::Profile::Saver, lid: wolfos_model::power_policy::Lid::PowerOff, bright: 0, exposed: false, vault: Some(wolfos_model::vault::Record { cost: wolfos_model::argon2id::Cost { blocks: 65536, passes: 3 }, salt: [255; 16], public: [255; 32], chip: false, spare: false }), patient: true, off_bar: 31, known: true, ease: Ease { light: true, wall: Wall::Dawn, accent: Accent::Frost, plain: true, contrast: true, sticky: false, pointer: 200, zoom: 300, look: Look::Glass, reader: true, language: Language::Turkish, rate: 75, loud: 5, keys: false, slow: 300, bounce: 0, ink: wolfos_model::comfort::Ink::Pink, filter: Filter::Blue, alert: Alert::Both, calm: true, edges: Edges::Rgb, board: Show::On } };
        let mut shown = Vec::new();
        s.text((b"US", b"US"), 1, Controls::new(), setup, [Info::default(); SCREENS], &mut |b: &[u8]| shown.extend_from_slice(b));
        s.all((b"US", b"US"), 1, Controls::new(), setup, [Info::default(); SCREENS], &mut |b: &[u8]| shown.extend_from_slice(b));
        let shown = String::from_utf8(shown).unwrap();
        for row in ["Second scale     75%", "Screen turned    0 degrees", "Second turned    90 degrees", "Second's place   left", "Bars and menu on screen 2", "Desktops         Each screen's", "Windows at start As left", "Do not disturb   On", "Text size        150%", "Terminal text    175%", "Letter edges     Stripes, red first", "Colours          Light", "Accent colour    Frost", "Wallpaper        Dawn", "Main button      Right", "Wheel            Moves the page", "Double press     700 ms", "Clock            12 hours", "Time zone        +00:00", "Pictures         view", "Notices          GUI+N", "WolfOS on disk   Not installed", "Update           Not possible", "Who uses it      Show", "Effects          None, for speed", "High contrast    On", "Colour filter    For blue-blind eyes", "Sticky keys      Off", "Slow keys        300 ms", "Bounce keys      Off", "Pointer colour   pink", "Motion           Off", "Notices also     Light up and sound", "Pointer size     200%", "Magnifier        300%", "Magnifier shape  lens", "Screen reader    On", "Reader voice     Türkçe", "Voice speed      75%", "Voice volume     5%", "Mouse keys       Off", "Screen keyboard  On", "Device           2-in-1", "Power profile    Power saver", "Lid closed       Power off"] {
            assert!(shown.contains(&format!("   {row}\r\n")), "{row}: {shown}");
        }
        assert!(shown.contains("Refresh rate     The screen's own"));
        for (row, want) in [
            (Row::SecondScale, Change::Scale(1, 1)),
            (Row::Turn(0), Change::Turn(0, 1)),
            (Row::Turn(1), Change::Turn(1, 1)),
            (Row::Place, Change::Place(1)),
            (Row::Primary, Change::Primary),
            (Row::Apart, Change::Apart),
            (Row::Keep, Change::Keep),
            (Row::Quiet, Change::Quiet),
            (Row::Words, Change::Words(1)),
            (Row::Letters, Change::Letters(1)),
            (Row::Type, Change::Type(1)),
            (Row::Edges, Change::Ease(Ease { edges: Edges::Rgb, ..Ease::PLAIN })),
            (Row::Colours, Change::Ease(Ease { light: true, ..Ease::PLAIN })),
            (Row::Accent, Change::Ease(Ease { accent: Accent::Frost, ..Ease::PLAIN })),
            (Row::Wall, Change::Ease(Ease { wall: Wall::Dawn, ..Ease::PLAIN })),
            (Row::Left, Change::Habits(Habits { left: true, ..Habits::PLAIN })),
            (Row::Paper, Change::Habits(Habits { paper: true, ..Habits::PLAIN })),
            (Row::Pair, Change::Habits(Habits { pair: 700, ..Habits::PLAIN })),
            (Row::Clock, Change::Habits(Habits { half: true, ..Habits::PLAIN })),
            (Row::Zone, Change::Zone(15)),
            (Row::Opens(2), Change::Opens(2, 1)),
            (Row::Do(Task::People), Change::Do(Task::People)),
            (Row::Do(Task::Update), Change::None),
            (Row::Effects, Change::Ease(Ease { plain: true, ..Ease::PLAIN })),
            (Row::Contrast, Change::Ease(Ease { contrast: true, ..Ease::PLAIN })),
            (Row::Filter, Change::Ease(Ease { filter: Filter::Red, ..Ease::PLAIN })),
            (Row::Sticky, Change::Ease(Ease { sticky: true, ..Ease::PLAIN })),
            (Row::Slow, Change::Ease(Ease { slow: 300, ..Ease::PLAIN })),
            (Row::Bounce, Change::Ease(Ease { bounce: 300, ..Ease::PLAIN })),
            (Row::Pointer, Change::Ease(Ease { pointer: 150, ..Ease::PLAIN })),
            (Row::Ink, Change::Ease(Ease { ink: wolfos_model::comfort::Ink::Black, ..Ease::PLAIN })),
            (Row::Motion, Change::Ease(Ease { calm: true, ..Ease::PLAIN })),
            (Row::Alert, Change::Ease(Ease { alert: Alert::Flash, ..Ease::PLAIN })),
            (Row::Magnifier, Change::Ease(Ease { zoom: 150, ..Ease::PLAIN })),
            (Row::Look, Change::Ease(Ease { look: Look::Glass, ..Ease::PLAIN })),
            (Row::Reader, Change::Ease(Ease { reader: true, ..Ease::PLAIN })),
            (Row::Voice, Change::Ease(Ease { language: Language::Turkish, ..Ease::PLAIN })),
            (Row::Rate, Change::Ease(Ease { rate: 150, ..Ease::PLAIN })),
            (Row::Loud, Change::Ease(Ease::PLAIN)),
            (Row::Keys, Change::Ease(Ease { keys: true, ..Ease::PLAIN })),
            (Row::Board, Change::Ease(Ease { board: Show::On, ..Ease::PLAIN })),
        ] {
            to(&mut s, row);
            assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), want);
        }
        to(&mut s, Row::Loud);
        for (loud, less) in [(100, 90), (5, 0), (0, 0)] {
            assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease { loud, ..Ease::PLAIN }), Change::Ease(Ease { loud: less, ..Ease::PLAIN }));
        }
        to(&mut s, Row::Magnifier);
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Ease(Ease { zoom: 800, ..Ease::PLAIN }));
        to(&mut s, Row::Pointer);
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
        for (row, want) in [(Row::Vault(Guard::Locks), Change::Vault(Guard::Locks)), (Row::Vault(Guard::Files), Change::Vault(Guard::Files)), (Row::Vault(Guard::Chip), Change::Vault(Guard::Chip)), (Row::Vault(Guard::Recovery), Change::Vault(Guard::Recovery)),
            (Row::Vault(Guard::Passphrase), Change::Vault(Guard::Passphrase)), (Row::Lid, Change::Lid(-1)), (Row::Power, Change::Power(-1)), (Row::Bright, Change::Bright(-1)), (Row::Device, Change::Device(-1)), (Row::Radio, Change::Radio), (Row::Rules, Change::None),
            (Row::App(3), Change::App(3, -1)), (Row::App(2), Change::App(2, -1)), (Row::App(1), Change::App(1, -1)), (Row::App(0), Change::App(0, -1)), (Row::Network, Change::Network)] {
            to(&mut s, row);
            assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), want);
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
        to(&mut s, Row::Screen);
        assert_eq!(s.key(RIGHT, true, 1, Controls::new(), Ease::PLAIN), Change::Screen(0, 1));
        let shown = |s: &Settings, screens| {
            let mut bytes = Vec::new();
            s.text((b"US", b"US"), 1, Controls::new(), Setup::PLAIN, screens, &mut |b: &[u8]| bytes.extend_from_slice(b));
            String::from_utf8(bytes).unwrap()
        };
        let on = Info { size: Some((1920, 1080)), offered: 0x7f, millimetres: None };
        let t = shown(&s, [on, Info { size: None, ..on }]);
        assert!(t.contains("> Screen size      1920x1080 \x1b[m") && t.contains("   Second screen    Off\r\n"), "{t:?}");
        to(&mut s, Row::Second);
        assert_eq!(s.key(LEFT, true, 1, Controls::new(), Ease::PLAIN), Change::Screen(1, -1));
        let t = shown(&s, [Info { offered: 0, ..on }, Info::default()]);
        assert!(t.contains("Screen size      1920x1080 (fixed)\r\n") && t.contains("> Second screen    None \x1b[m"), "{t:?}");
    }
}
