//! How the desktop's screens stand together (ADR-0455): each one's interface
//! scale and turn, where the second is, which has the bars, and whether both
//! show the same. The user's choices, what they make of the screens there
//! are, and how they are written in `settings.conf`.

use crate::vault::Record;
use crate::display_layout::{Arrangement, Layout};
use crate::display_viewport::{AUTO, Area, SCALES};
use crate::device_profile::Profile;
use crate::comfort::{Alert, Edges, Filter, Ink, PAUSES};
use crate::screen_keys::Show;
use crate::power_policy::{self, Lid};
use crate::ease::{Ease, POINTERS};
use crate::lens::{Look, ZOOMS};
use crate::speech::{Language, RATES};
use crate::habits::Habits;
use crate::theme::{Accent, Wall};
use crate::screen_modes::SCREENS;

/// How far a screen stands turned, clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Turn {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

pub const TURNS: [(Turn, &str); 4] = [(Turn::None, "0"), (Turn::Quarter, "90"), (Turn::Half, "180"), (Turn::ThreeQuarters, "270")];

/// Where a turned picture's pixels go in a screen's memory: the first, and
/// how far the next one across and the next one down are from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steps {
    pub start: usize,
    pub across: isize,
    pub down: isize,
}

impl Turn {
    /// A size as it stands turned.
    pub fn facing<T>(self, (width, height): (T, T)) -> (T, T) {
        match self {
            Self::None | Self::Half => (width, height),
            Self::Quarter | Self::ThreeQuarters => (height, width),
        }
    }

    /// For a screen of `width` x `height` pixels, `stride` from row to row,
    /// and a picture whose corner is at `inset` of the turned screen.
    pub fn steps(self, (width, height): (u32, u32), stride: usize, inset: (u32, u32)) -> Steps {
        let (last, below) = (width as usize - 1, (height as usize - 1) * stride);
        let row = stride as isize;
        let (start, across, down) = match self {
            Self::None => (0, 1, row),
            Self::Quarter => (last, row, -1),
            Self::Half => (below + last, -1, -row),
            Self::ThreeQuarters => (below, -row, 1),
        };
        let start = start as isize + inset.0 as isize * across + inset.1 as isize * down;
        Steps { start: start as usize, across, down }
    }

    /// Where the pixels `area` of the turned picture, whose corner is at
    /// `inset`, are on a screen of `width` x `height` pixels: those
    /// [`Self::steps`] leads to.
    pub fn placed(self, (width, height): (u32, u32), inset: (u32, u32), area: Area) -> Area {
        let Area { width: across, height: down, .. } = area;
        let (x, y) = (area.x + inset.0, area.y + inset.1);
        match self {
            Self::None => Area { x, y, ..area },
            Self::Quarter => Area { x: width - y - down, y: x, width: down, height: across },
            Self::Half => Area { x: width - x - across, y: height - y - down, ..area },
            Self::ThreeQuarters => Area { x: y, y: height - x - across, width: down, height: across },
        }
    }

    /// Where the pixel at `at` of a screen of `width` x `height` is in the
    /// turned picture whose corner is at `inset`: what [`Self::placed`] undoes.
    pub fn shown(self, (width, height): (u32, u32), inset: (u32, u32), (x, y): (u32, u32)) -> (i32, i32) {
        let (x, y) = (x.min(width - 1), y.min(height - 1));
        let (across, down) = match self {
            Self::None => (x, y),
            Self::Quarter => (y, width - 1 - x),
            Self::Half => (width - 1 - x, height - 1 - y),
            Self::ThreeQuarters => (height - 1 - y, x),
        };
        (across as i32 - inset.0 as i32, down as i32 - inset.1 as i32)
    }

    pub fn name(self) -> &'static str {
        TURNS[self as usize].1
    }

    pub fn find(name: &[u8]) -> Option<Self> {
        TURNS.iter().find(|(_, own)| own.as_bytes() == name).map(|&(turn, _)| turn)
    }

    pub fn step(self, step: i8) -> Self {
        TURNS[(self as isize + isize::from(step)).rem_euclid(4) as usize].0
    }
}

/// Where the second screen is, seen from the first, or that it shows the
/// same desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Right,
    Left,
    Above,
    Below,
    Mirror,
}

pub const PLACES: [(Place, &str); 5] =
    [(Place::Right, "right"), (Place::Left, "left"), (Place::Above, "above"), (Place::Below, "below"), (Place::Mirror, "mirror")];

impl Place {
    pub fn name(self) -> &'static str {
        PLACES[self as usize].1
    }

    pub fn find(name: &[u8]) -> Option<Self> {
        PLACES.iter().find(|(_, own)| own.as_bytes() == name).map(|&(place, _)| place)
    }

    pub fn step(self, step: i8) -> Self {
        PLACES[(self as isize + isize::from(step)).rem_euclid(PLACES.len() as isize) as usize].0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    /// Percent, or `AUTO`.
    pub scales: [u16; SCREENS],
    pub turns: [Turn; SCREENS],
    pub place: Place,
    /// The screen with the bars, where there is one.
    pub primary: u8,
    /// How large text windows write, in percent, or `AUTO`: one of `LETTERS`.
    pub letters: u16,
    /// The same for WolfTerminal and WolfEditor: one of `TYPE` (ADR-0621).
    pub typed: u16,
    /// High contrast, sticky keys and the pointer's size (ADR-0458).
    pub ease: Ease,
    /// The kind of machine the user says it is, or what the firmware says
    /// (ADR-0469).
    pub device: Option<Profile>,
    /// Each screen shows a desktop of its own (ADR-0497).
    pub apart: bool,
    /// Windows are open again as they were left (ADR-0498).
    pub keep: bool,
    /// Notices are kept, not shown as they come (ADR-0499).
    pub quiet: bool,
    /// What it does about power, and what closing its lid does (ADR-0487).
    pub power: power_policy::Profile,
    pub lid: Lid,
    /// How bright a laptop's own screen is, in percent; 0 is as it was
    /// found (ADR-0510).
    pub bright: u8,
    /// The memory may be put on the disk where whoever has the disk can read
    /// it (ADR-0513).
    pub exposed: bool,
    /// The passphrase there is (ADR-0524), and that the desktop asks for it
    /// only when it is told to, not when the machine was left.
    pub vault: Option<Record>,
    pub patient: bool,
    /// The language the desktop and its programs write (ADR-0533).
    pub words: Language,
    /// The desktop's own applications that are on the taskbar only while
    /// they run, a bit each, and that its keys were looked at (ADR-0625).
    pub off_bar: u16,
    pub known: bool,
    /// Their mouse, clock, files and keys (ADR-0627).
    pub habits: Habits,
}

/// The sizes text windows offer: `AUTO`, and those whose cells are whole units.
pub const LETTERS: [u16; 4] = [AUTO, 100, 150, 200];
/// The sizes of a terminal's letters: `AUTO`, which goes with the rest, and
/// those whose cells of 8x16 are whole units.
pub const TYPE: [u16; 8] = [AUTO, 75, 100, 125, 150, 175, 200, 250];
/// A canvas from this size on has text half as large again by itself: it is
/// that large because its pixels are small.
const ROOMY: (u32, u32) = (1600, 900);

/// The size `letters` stands for where the bars are on a canvas of this size.
pub fn letters(letters: u16, (width, height): (u32, u32)) -> u16 {
    match letters {
        AUTO if width >= ROOMY.0 && height >= ROOMY.1 => 150,
        AUTO => 100,
        chosen => chosen,
    }
}

impl Default for Setup {
    fn default() -> Self {
        Self::PLAIN
    }
}

impl Setup {
    /// Whether the desktop is drawn the same with both: they differ in no more
    /// than what is heard, how long a key is held, and what the machine does
    /// by itself. No screen is painted anew for that.
    pub fn looks_as(self, other: Self) -> bool {
        let Ease { language, rate, loud, slow, bounce, alert, .. } = other.ease;
        let ease = Ease { language, rate, loud, slow, bounce, alert, ..self.ease };
        let Self { power, lid, bright, keep, patient, .. } = other;
        let habits = Habits { half: self.habits.half, ..other.habits };
        Self { ease, power, lid, bright, keep, patient, habits, ..self } == other
    }

    pub const PLAIN: Self = Self { scales: [AUTO; SCREENS], turns: [Turn::None; SCREENS], place: Place::Right, primary: 0, letters: AUTO, typed: AUTO, ease: Ease::PLAIN, device: None, apart: false, keep: false, quiet: false, power: power_policy::Profile::Balanced, lid: Lid::Dark, bright: 0, exposed: false, vault: None, patient: false, words: Language::English, off_bar: 0, known: false, habits: Habits::PLAIN };

    /// The primary among the screens that are on, and where each one that
    /// shows desktop of its own is, given how large a canvas each shows.
    /// Mirrored, only the primary does.
    pub fn arrange(&self, canvases: [Option<(u32, u32)>; SCREENS]) -> Option<(u8, Layout)> {
        let primary = Some(usize::from(self.primary)).filter(|&n| canvases.get(n).is_some_and(Option::is_some))
            .or_else(|| canvases.iter().position(Option::is_some))?;
        let mut layout = Layout::new(Arrangement::Extended);
        let mut attach = |n: usize| {
            let (w, h) = canvases[n]?;
            layout.attach(n as u8, w, h).ok()
        };
        if self.place == Place::Mirror {
            attach(primary)?;
            return Some((primary as u8, layout));
        }
        // The one above or to the left begins the canvas.
        let flipped = matches!(self.place, Place::Left | Place::Above);
        for n in if flipped { [1, 0] } else { [0, 1] } {
            attach(n);
        }
        if let ([Some(first), Some(second)], Place::Above | Place::Below) = (canvases, self.place) {
            let (moved, over) = if flipped { (0, second) } else { (1, first) };
            layout.place(moved, 0, over.1 as i32).ok()?;
        }
        layout.set_primary(primary as u8).ok()?;
        Some((primary as u8, layout))
    }

    /// The lines of `settings.conf` for what differs from the plain setup.
    /// The first scale stands for both unless the second has its own.
    pub fn store(&self, out: &mut impl FnMut(&[u8])) {
        let number = |value: u16| [100, 10, 1].map(|place| b'0' + (value / place % 10) as u8);
        if self.scales != [AUTO; SCREENS] {
            out(b"scale=");
            out(&number(self.scales[0]));
            out(b"\n");
        }
        if self.scales[1] != self.scales[0] {
            out(b"scale2=");
            out(&number(self.scales[1]));
            out(b"\n");
        }
        for (turn, name) in self.turns.into_iter().zip([&b"turn="[..], b"turn2="]) {
            if turn != Turn::None {
                out(name);
                out(turn.name().as_bytes());
                out(b"\n");
            }
        }
        if self.place != Place::Right {
            out(b"second=");
            out(self.place.name().as_bytes());
            out(b"\n");
        }
        if self.primary != 0 {
            out(b"primary=");
            out(&[b'1' + self.primary, b'\n']);
        }
        if self.letters != LETTERS[0] {
            out(b"text=");
            out(&number(self.letters));
            out(b"\n");
        }
        if self.typed != AUTO {
            out(b"type=");
            out(&number(self.typed));
            out(b"\n");
        }
        for (on, line) in [(self.ease.light, &b"theme=light\n"[..]), (self.ease.contrast, b"contrast=1\n"), (self.ease.sticky, b"sticky=1\n"), (self.ease.reader, b"reader=1\n"), (self.ease.keys, b"mousekeys=1\n"), (self.apart, b"apart=1\n"), (self.keep, b"windows=kept\n"), (self.quiet, b"quiet=1\n"), (self.ease.calm, b"motion=0\n"), (self.ease.plain, b"effects=0\n"), (self.known, b"known=1\n")] {
            if on {
                out(line);
            }
        }
        if self.off_bar != 0 {
            out(b"offbar=");
            out(&number(self.off_bar));
            out(b"\n");
        }
        if self.ease.pointer != POINTERS[0] {
            out(b"pointer=");
            out(&number(self.ease.pointer));
            out(b"\n");
        }
        if self.ease.zoom != ZOOMS[0] {
            out(b"magnify=");
            out(&number(self.ease.zoom));
            out(b"\n");
        }
        for (value, own, name) in [(self.ease.rate, 100, &b"voicespeed="[..]), (self.ease.loud.into(), 100, b"voicevolume="), (self.ease.slow, 0, b"slowkeys="), (self.ease.bounce, 0, b"bouncekeys=")] {
            if value != own {
                out(name);
                out(&number(value));
                out(b"\n");
            }
        }
        for (own, value, name) in [
            (self.ease.language == Language::English, self.ease.language.code(), &b"voice="[..]),
            (self.ease.look == Look::Screen, self.ease.look.name(), b"magnifier="),
            (self.ease.ink == Ink::White, self.ease.ink.name(), b"pointercolour="),
            (self.ease.filter == Filter::Plain, self.ease.filter.name(), b"colourfilter="),
            (self.ease.edges == Edges::Grey, self.ease.edges.name(), b"letteredges="),
            (self.ease.alert == Alert::Line, self.ease.alert.name(), b"alerts="),
            (self.ease.board == Show::Auto, self.ease.board.name(), b"screenkeys="),
            (self.ease.accent == Accent::Amber, self.ease.accent.name(), b"accent="),
            (self.ease.wall == Wall::Mountains, self.ease.wall.name(), b"wallpaper="),
        ] {
            if !own {
                out(name);
                out(value.as_bytes());
                out(b"\n");
            }
        }
        self.habits.store(out);
        if self.bright != 0 {
            out(b"brightness=");
            out(&number(self.bright.into()));
            out(b"\n");
        }
        if let Some(profile) = self.device {
            out(b"device=");
            out(profile.code().as_bytes());
            out(b"\n");
        }
        if let Some(vault) = &self.vault {
            out(b"vault=");
            out(&vault.text());
            out(b"\n");
        }
        if self.patient {
            out(b"autolock=0\n");
        }
        if self.words != self.ease.language {
            // After `voice`, which stands for both.
            out(b"language=");
            out(self.words.code().as_bytes());
            out(b"\n");
        }
        for (own, value, name) in [
            (self.power == Self::PLAIN.power, self.power.code(), &b"power="[..]),
            (self.lid == Self::PLAIN.lid, self.lid.code(), b"lid="),
            (!self.exposed, "unprotected", b"hibernation="),
        ] {
            if !own {
                out(name);
                out(value.as_bytes());
                out(b"\n");
            }
        }
    }

    /// Take a line of `settings.conf`. False if it is none of these or not a
    /// value the desktop offers; nothing changes then.
    pub fn load(&mut self, name: &[u8], value: &[u8]) -> bool {
        let number = || {
            let digits = (1..=3).contains(&value.len()) && value.iter().all(u8::is_ascii_digit);
            digits.then(|| value.iter().fold(0, |n, b| n * 10 + u16::from(b - b'0')))
        };
        let scale = || number().filter(|v| SCALES.contains(v));
        let switch = |value: &[u8]| match value {
            b"0" => Some(false),
            b"1" => Some(true),
            _ => None,
        };
        let done = match name {
            b"scale" => scale().map(|scale| self.scales = [scale; SCREENS]),
            b"scale2" => scale().map(|scale| self.scales[1] = scale),
            b"text" => number().filter(|v| LETTERS.contains(v)).map(|v| self.letters = v),
            b"type" => number().filter(|v| TYPE.contains(v)).map(|v| self.typed = v),
            b"theme" => match value {
                b"light" => Some(self.ease.light = true),
                b"dark" => Some(self.ease.light = false),
                _ => None,
            },
            b"contrast" => switch(value).map(|on| self.ease.contrast = on),
            b"sticky" => switch(value).map(|on| self.ease.sticky = on),
            b"reader" => switch(value).map(|on| self.ease.reader = on),
            b"apart" => switch(value).map(|on| self.apart = on),
            b"windows" => (value == b"kept").then(|| self.keep = true),
            b"quiet" => switch(value).map(|on| self.quiet = on),
            b"mousekeys" => switch(value).map(|on| self.ease.keys = on),
            b"magnify" => number().filter(|v| ZOOMS.contains(v)).map(|v| self.ease.zoom = v),
            b"pointer" => number().filter(|v| POINTERS.contains(v)).map(|v| self.ease.pointer = v),
            b"magnifier" => Look::find(value).map(|look| self.ease.look = look),
            b"pointercolour" => Ink::find(value).map(|ink| self.ease.ink = ink),
            b"colourfilter" => Filter::find(value).map(|filter| self.ease.filter = filter),
            b"letteredges" => Edges::find(value).map(|edges| self.ease.edges = edges),
            b"alerts" => Alert::find(value).map(|alert| self.ease.alert = alert),
            b"motion" => switch(value).map(|on| self.ease.calm = !on),
            b"effects" => switch(value).map(|on| self.ease.plain = !on),
            b"known" => switch(value).map(|on| self.known = on),
            b"offbar" => number().filter(|&value| value < 32).map(|value| self.off_bar = value),
            b"wallpaper" => Wall::find(value).map(|wall| self.ease.wall = wall),
            b"accent" => Accent::find(value).map(|accent| self.ease.accent = accent),
            b"slowkeys" => number().filter(|v| PAUSES.contains(v)).map(|v| self.ease.slow = v),
            b"bouncekeys" => number().filter(|v| PAUSES.contains(v)).map(|v| self.ease.bounce = v),
            b"screenkeys" => Show::find(value).map(|show| self.ease.board = show),
            b"voice" => Language::find(value).map(|language| (self.ease.language, self.words) = (language, language)),
            b"language" => Language::find(value).map(|language| self.words = language),
            b"voicespeed" => number().filter(|v| RATES.contains(v)).map(|v| self.ease.rate = v),
            b"voicevolume" => number().filter(|&v| v <= 100).map(|v| self.ease.loud = v as u8),
            b"hibernation" => (value == b"unprotected").then(|| self.exposed = true),
            b"vault" => Record::read(value).map(|record| self.vault = Some(record)),
            b"autolock" => switch(value).map(|on| self.patient = !on),
            b"brightness" => number().filter(|v| (1..=100).contains(v)).map(|v| self.bright = v as u8),
            b"device" => Profile::find(value).map(|profile| self.device = Some(profile)),
            b"power" => power_policy::Profile::find(value).map(|power| self.power = power),
            b"lid" => Lid::find(value).map(|lid| self.lid = lid),
            b"turn" => Turn::find(value).map(|turn| self.turns[0] = turn),
            b"turn2" => Turn::find(value).map(|turn| self.turns[1] = turn),
            b"second" => Place::find(value).map(|place| self.place = place),
            b"primary" => match value {
                [digit @ b'1'..=b'2'] => Some(self.primary = digit - b'1'),
                _ => None,
            },
            _ => self.habits.load(name, value),
        };
        done.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_pictures_parts_are_where_its_pixels_go() {
        let (screen, stride, inset) = ((13, 9), 16usize, (2, 1));
        for (turn, _) in TURNS {
            let (width, height) = turn.facing(screen);
            let steps = turn.steps(screen, stride, inset);
            for (x, y, w, h) in [(0, 0, 1, 1), (1, 2, 4, 3), (0, 0, width - 2, height - 1), (width - 5, height - 4, 3, 2)] {
                let place = turn.placed(screen, inset, Area { x, y, width: w, height: h });
                let mut pixels: std::vec::Vec<_> = (0..h).flat_map(|j| (0..w).map(move |i| (i, j)))
                    .map(|(i, j)| {
                        let at = steps.start as isize + (x + i) as isize * steps.across + (y + j) as isize * steps.down;
                        (at as usize / stride, at as usize % stride)
                    })
                    .collect();
                pixels.sort_unstable();
                let placed: std::vec::Vec<_> = (place.y..place.y + place.height)
                    .flat_map(|j| (place.x..place.x + place.width).map(move |i| (j as usize, i as usize)))
                    .collect();
                assert_eq!(pixels, placed, "{turn:?}");
                for (i, j) in (0..h).flat_map(|j| (0..w).map(move |i| (i, j))) {
                    let one = turn.placed(screen, inset, Area { x: x + i, y: y + j, width: 1, height: 1 });
                    assert_eq!(turn.shown(screen, inset, (one.x, one.y)), ((x + i) as i32, (y + j) as i32), "{turn:?}");
                }
            }
        }
    }

    #[test]
    fn every_pixel_of_a_turned_picture_has_its_place() {
        // 3x2 pixels in rows of 4; the picture says which goes where.
        for (turn, want) in [
            (Turn::None, [[0, 1, 2], [3, 4, 5]]),
            // Standing on its right side, the picture's top is at the left.
            (Turn::Quarter, [[4, 2, 0], [5, 3, 1]]),
            (Turn::Half, [[5, 4, 3], [2, 1, 0]]),
            (Turn::ThreeQuarters, [[1, 3, 5], [0, 2, 4]]),
        ] {
            let (width, height) = turn.facing((3, 2));
            let mut memory = [9; 8];
            let steps = turn.steps((3, 2), 4, (0, 0));
            for y in 0..height as isize {
                for x in 0..width as isize {
                    memory[(steps.start as isize + x * steps.across + y * steps.down) as usize] = y * width as isize + x;
                }
            }
            assert_eq!([[memory[0], memory[1], memory[2]], [memory[4], memory[5], memory[6]]], want, "{turn:?}");
            assert_eq!((memory[3], memory[7]), (9, 9), "between rows");
            // A smaller picture starts further in.
            let one = turn.steps((3, 2), 4, (width - 1, height - 1));
            assert_eq!(memory[one.start], 5);
        }
    }

    #[test]
    fn the_second_screen_stands_on_every_side() {
        let areas = |place, primary| {
            let (main, layout) = Setup { place, primary, ..Setup::PLAIN }.arrange([Some((1280, 720)), Some((800, 600))]).unwrap();
            let area = |n| layout.area(n).map(|a| (a.x, a.y));
            let bounds = layout.bounds().unwrap();
            assert_eq!((bounds.x, bounds.y), (0, 0));
            (main, area(0), area(1), (bounds.w, bounds.h))
        };
        assert_eq!(areas(Place::Right, 0), (0, Some((0, 0)), Some((1280, 0)), (2080, 720)));
        assert_eq!(areas(Place::Left, 1), (1, Some((800, 0)), Some((0, 0)), (2080, 720)));
        assert_eq!(areas(Place::Above, 0), (0, Some((0, 600)), Some((0, 0)), (1280, 1320)));
        assert_eq!(areas(Place::Below, 0), (0, Some((0, 0)), Some((0, 720)), (1280, 1320)));
        assert_eq!(areas(Place::Mirror, 0), (0, Some((0, 0)), None, (1280, 720)));
        assert_eq!(areas(Place::Mirror, 1), (1, None, Some((0, 0)), (800, 600)));
        // One alone has everything, whatever was chosen for two.
        for (place, _) in PLACES {
            let (main, layout) = Setup { place, primary: 1, ..Setup::PLAIN }.arrange([Some((640, 480)), None]).unwrap();
            assert_eq!((main, layout.area(0).map(|a| (a.x, a.y)), layout.count()), (0, Some((0, 0)), 1), "{place:?}");
        }
        assert!(Setup::PLAIN.arrange([None, None]).is_none());
    }

    #[test]
    fn a_large_canvas_has_larger_text_unless_one_was_chosen() {
        for (canvas, want) in [((640, 480), 100), ((1280, 720), 100), ((1600, 800), 100), ((1920, 1080), 150), ((3840, 2160), 150)] {
            assert_eq!(letters(AUTO, canvas), want, "{canvas:?}");
            assert_eq!([100, 150, 200].map(|size| letters(size, canvas)), [100, 150, 200]);
        }
    }

    const RECORD: Record = Record { cost: crate::argon2id::Cost { blocks: 64, passes: 3 }, salt: [7; 16], public: [9; 32], chip: false, spare: false };

    #[test]
    fn choices_are_kept_and_nonsense_is_not() {
        let text = |setup: Setup| {
            let mut text = Vec::new();
            setup.store(&mut |part: &[u8]| text.extend_from_slice(part));
            String::from_utf8(text).unwrap()
        };
        let read = |text: &str| {
            let mut setup = Setup::PLAIN;
            for line in text.lines() {
                let (name, value) = line.split_once('=').unwrap();
                assert!(setup.load(name.as_bytes(), value.as_bytes()), "{line}");
            }
            setup
        };
        assert_eq!(text(Setup::PLAIN), "");
        for scales in [[150, 150], [100, 200], [0, 75], [400, 0]] {
            for (turn, _) in TURNS {
                for (place, _) in PLACES {
                    let setup = Setup { off_bar: 5, known: true, habits: Habits { left: true, pair: 300, ..Habits::PLAIN }, words: Language::Turkish, scales, turns: [turn, turn.step(1)], place, primary: scales[1] as u8 & 1, letters: 150, typed: if turn == Turn::Half { 125 } else { AUTO }, apart: turn == Turn::Half, keep: turn == Turn::Quarter, quiet: turn == Turn::None, power: power_policy::Profile::Performance, lid: Lid::PowerOff, bright: 60, exposed: turn == Turn::None, vault: (turn == Turn::Half).then_some(RECORD), patient: turn == Turn::None, device: Profile::step(None, scales[0] as i8 & 7), ease: Ease { light: turn == Turn::Quarter, wall: Wall::Sea, accent: Accent::Amber.step(scales[0] as i8 & 3), plain: turn == Turn::Half, contrast: turn == Turn::None, sticky: place == Place::Left, pointer: 150, zoom: 300, look: Look::Strip.step(scales[0] as i8 & 1), reader: turn == Turn::Half, language: Language::Turkish, rate: 300, loud: 5, keys: place == Place::Below, slow: 600, bounce: 0, ink: Ink::Pink, filter: Filter::Blue, alert: Alert::Flash, calm: turn == Turn::Half, edges: Edges::Bgr, board: if place == Place::Below { Show::On } else { Show::Off } } };
                    assert_eq!(read(&text(setup)), setup);
                }
            }
        }
        assert_eq!(text(Setup { scales: [150; 2], ..Setup::PLAIN }), "scale=150\n");
        let all = Setup { habits: Habits { half: true, paper: true, ..Habits::PLAIN }, words: Language::Turkish, scales: [100, 75], turns: [Turn::Half, Turn::ThreeQuarters], place: Place::Mirror, primary: 1, letters: 200, typed: 75, power: power_policy::Profile::Saver, lid: Lid::PowerOff, bright: 5, exposed: true, vault: Some(RECORD), patient: true, off_bar: 31, known: true, device: Some(Profile::Server), apart: true, keep: true, quiet: true, ease: Ease { light: true, wall: Wall::Plain, accent: Accent::Stone, plain: true, contrast: true, sticky: true, pointer: 200, zoom: 800, look: Look::Strip, reader: true, language: Language::Turkish, rate: 400, loud: 90, keys: true, slow: 900, bounce: 300, ink: Ink::Yellow, filter: Filter::Green, alert: Alert::Both, calm: true, edges: Edges::Rgb, board: Show::Off } };
        assert_eq!(text(all), "scale=100\nscale2=075\nturn=180\nturn2=270\nsecond=mirror\nprimary=2\ntext=200\ntype=075\ntheme=light\ncontrast=1\nsticky=1\nreader=1\nmousekeys=1\napart=1\nwindows=kept\nquiet=1\nmotion=0\neffects=0\nknown=1\noffbar=031\npointer=200\nmagnify=800\nvoicespeed=400\nvoicevolume=090\nslowkeys=900\nbouncekeys=300\nvoice=tr\nmagnifier=strip\npointercolour=yellow\ncolourfilter=green\nletteredges=rgb\nalerts=both\nscreenkeys=off\naccent=stone\nwallpaper=plain\nwheel=paper\nclock=12\nbrightness=005\ndevice=server\nvault=014000000003070707070707070707070707070707070909090909090909090909090909090909090909090909090909090909090909\nautolock=0\npower=saver\nlid=off\nhibernation=unprotected\n");
        // What the voice speaks is what is written, unless that is said too.
        let apart = Setup { words: Language::English, ease: Ease { language: Language::Turkish, ..Ease::PLAIN }, ..Setup::PLAIN };
        assert_eq!((text(apart), read("voice=tr\n").words), ("voice=tr\nlanguage=en\n".into(), Language::Turkish));
        for setup in [apart, Setup { words: Language::Turkish, ..Setup::PLAIN }] {
            assert_eq!(read(&text(setup)), setup);
        }
        let mut setup = all;
        for (name, value) in [("language", "xx"), ("scale", "110"), ("scale", ""), ("scale2", "1000"), ("turn", "45"), ("second", "behind"), ("primary", "3"), ("primary", ""), ("text", "125"), ("type", "110"), ("type", "big"), ("theme", "blue"), ("contrast", "2"), ("sticky", "on"), ("pointer", "400"), ("magnify", "250"), ("reader", "yes"), ("mousekeys", ""), ("slowkeys", "250"), ("bouncekeys", "x"), ("pointercolour", "mauve"), ("colourfilter", ""), ("alerts", "1"), ("device", "toaster"), ("power", "fast"), ("lid", ""), ("brightness", "0"), ("brightness", "101"), ("hibernation", "1"), ("vault", ""), ("vault", "01"), ("autolock", "yes"), ("colour", "1"), ("accent", "blue"), ("effects", "some"), ("wallpaper", "beach"), ("clock", "24")] {
            assert!(!setup.load(name.as_bytes(), value.as_bytes()), "{name}={value}");
        }
        assert_eq!(setup, all);
    }
}
