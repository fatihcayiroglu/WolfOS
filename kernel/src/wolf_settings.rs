//! WolfSettings (ADR-0332): the desktop's settings application. A short
//! list of settings, chosen with Up and Down and changed with Left, Right,
//! Enter or Space; the desktop applies each change at once and keeps the
//! values in a file, `FILE`, on its WolfFS volume. Pure: it keeps the
//! selection and turns keys into changes, the screen into text, and the
//! values into the file's text and back.

use wolfos_model::audio_service::Controls;
use wolfos_model::key_layouts::KeyLayout;
use wolfos_model::civil_time::{parse_zone, zone_text};
use wolfos_model::display_viewport::SCALES;
use wolfos_model::screen_modes::{self, Info, SCREENS};

/// HID usages the settings read.
const RIGHT: u16 = 0x4f;
const LEFT: u16 = 0x50;
const DOWN: u16 = 0x51;
const UP: u16 = 0x52;
const ENTER: u16 = 0x28;
const SPACE: u16 = 0x2c;

/// Pointer speeds the desktop offers: motion is multiplied by this.
pub const SPEEDS: [u8; 3] = [1, 2, 3];

/// The settings, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Layout,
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
}

const ROWS: [Row; 8] = [Row::Layout, Row::Speed, Row::Volume, Row::Mute, Row::Scale, Row::Screen, Row::Second, Row::Other];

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
    /// Use this pointer speed.
    Speed(u8),
    Volume(u8),
    Mute(bool),
    /// The next larger interface scale the screen has room for (+1) or the
    /// one before (-1).
    Scale(i8),
    /// The next size this screen offers (+1) or the one before (-1).
    Screen(usize, i8),
}

/// The file the desktop keeps its settings in, at the volume's root.
pub const FILE: &str = "settings.conf";
/// The most bytes that file holds when written here.
pub const FILE_BYTES: usize = 128;

/// Settings read back from `FILE`: each one only if its line was there
/// and its value one the desktop offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    pub layout: Option<KeyLayout>,
    pub other: Option<KeyLayout>,
    pub speed: Option<u8>,
    pub volume: Option<u8>,
    pub muted: Option<bool>,
    /// Percent; 0 follows the screen.
    pub scale: Option<u16>,
    /// Minutes east of UTC.
    pub zone: Option<i16>,
    pub screens: Screens,
}

/// The size chosen for each screen, if one was; None inside for a second
/// screen switched off.
pub type Screens = [Option<Option<(u32, u32)>>; SCREENS];

/// The file's text for these values, a line each; a scale, a time zone,
/// screen sizes and another layout than US only if one was chosen.
pub fn store((layout, other): (KeyLayout, KeyLayout), speed: u8, audio: Controls, scale: u16, zone: i16, screens: Screens, out: &mut [u8; FILE_BYTES]) -> usize {
    let mut n = 0;
    let volume = digits(audio.volume().into());
    let percent = digits(scale);
    let chosen: [&[u8]; 3] = if scale == 0 { [b""; 3] } else { [b"scale=", &percent, b"\n"] };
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
        chosen[0],
        chosen[1],
        chosen[2],
        place[0],
        place[1],
        place[2],
        &b"other="[..if other == KeyLayout::Us { 0 } else { 6 }],
        if other == KeyLayout::Us { b"" } else { other.code().as_bytes() },
        if other == KeyLayout::Us { b"" } else { b"\n" },
    ] {
        out[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    for (chosen, name) in screens.into_iter().zip([&b"screen="[..], b"screen2="]) {
        let Some(size) = chosen else { continue };
        let mut text = [0u8; 11];
        for part in [name, size.map_or(b"off", |size| screen_modes::text(size, &mut text)), b"\n"] {
            out[n..n + part.len()].copy_from_slice(part);
            n += part.len();
        }
    }
    n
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
            (b"scale", _) => { if let Some(v) = percent(value).filter(|v| SCALES.contains(v)) { stored.scale = Some(v); } }
            (b"zone", _) => { if let Some(v) = parse_zone(value) { stored.zone = Some(v); } }
            (b"screen2", b"off") => stored.screens[1] = Some(None),
            (b"screen", _) => { if let Some(size) = screen_modes::parse(value) { stored.screens[0] = Some(Some(size)); } }
            (b"screen2", _) => { if let Some(size) = screen_modes::parse(value) { stored.screens[1] = Some(Some(size)); } }
            (b"muted", b"0") => stored.muted = Some(false),
            (b"muted", b"1") => stored.muted = Some(true),
            _ => {}
        }
    }
    stored
}

/// The window's last row: where the values are kept, or that they could
/// not be written.
pub const fn stored_note(written: Option<bool>) -> &'static [u8] {
    match written {
        None => b" Kept in WolfFS: settings.conf",
        Some(true) => b" Saved to WolfFS: settings.conf",
        Some(false) => b" Not saved: WolfFS refused it",
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    row: usize,
}

impl Settings {
    pub const fn new() -> Self {
        Self { row: 0 }
    }

    pub const fn selected(&self) -> Row {
        ROWS[self.row]
    }

    /// A key press, given the speed in use. Releases change nothing.
    pub fn key(&mut self, usage: u16, down: bool, speed: u8, audio: Controls) -> Change {
        if !down {
            return Change::None;
        }
        let step: isize = match usage {
            UP => {
                self.row = self.row.saturating_sub(1);
                return Change::Selection;
            }
            DOWN => {
                self.row = (self.row + 1).min(ROWS.len() - 1);
                return Change::Selection;
            }
            LEFT => -1,
            RIGHT | ENTER | SPACE => 1,
            _ => return Change::None,
        };
        match self.selected() {
            Row::Layout => Change::Layout(step as i8),
            Row::Other => Change::Other(step as i8),
            Row::Speed => {
                let at = SPEEDS.iter().position(|&s| s == speed).unwrap_or(0) as isize;
                let next = (at + step).rem_euclid(SPEEDS.len() as isize) as usize;
                Change::Speed(SPEEDS[next])
            }
            Row::Volume => Change::Volume((isize::from(audio.volume()) + step * 5).clamp(0, 100) as u8),
            Row::Mute => Change::Mute(!audio.muted()),
            Row::Scale => Change::Scale(step as i8),
            Row::Screen => Change::Screen(0, step as i8),
            Row::Second => Change::Screen(1, step as i8),
        }
    }

    /// The window's text for the current values, as terminal output.
    pub fn text(&self, (layout, other): (&[u8], &[u8]), speed: u8, audio: Controls, scale: u16, screens: [Info; SCREENS], out: &mut impl FnMut(&[u8])) {
        out(b"\x1b[H\x1b[2J \x1b[1mWolfSettings\x1b[m\r\n\r\n");
        for (index, row) in ROWS.iter().enumerate() {
            out(if index == self.row { b" \x1b[7m> " } else { b"   " });
            match row {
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
                Row::Scale => {
                    out(b"Interface scale  ");
                    if scale == 0 {
                        out(b"Auto");
                    } else {
                        let value = digits(scale);
                        out(&value[usize::from(scale < 100)..]);
                        out(b"%");
                    }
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
            out(if index == self.row { b" \x1b[m\r\n" } else { b"\r\n" });
        }
        out(b"\r\n Audio: no admitted device\r\n Mic consent: WolfTerminal mic command\r\n Up/Down choose, Left/Right change");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn layouts(place: usize) -> (KeyLayout, KeyLayout) {
        (KeyLayout::at(place), KeyLayout::Us)
    }

    fn text(s: &Settings, layout: &[u8], speed: u8) -> String {
        let mut bytes = Vec::new();
        s.text((layout, b"Greek"), speed, Controls::new(), 0, [Info::default(); SCREENS], &mut |b: &[u8]| bytes.extend_from_slice(b));
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn up_and_down_choose_a_row_and_stop_at_the_ends() {
        let mut s = Settings::new();
        assert_eq!(s.selected(), Row::Layout);
        assert_eq!(s.key(UP, true, 1, Controls::new()), Change::Selection);
        assert_eq!(s.selected(), Row::Layout);
        assert_eq!(s.key(DOWN, true, 1, Controls::new()), Change::Selection);
        assert_eq!(s.selected(), Row::Speed);
        assert_eq!(s.key(DOWN, true, 1, Controls::new()), Change::Selection);
        assert_eq!(s.selected(), Row::Volume);
        s.key(DOWN, true, 1, Controls::new());
        assert_eq!(s.selected(), Row::Mute);
        s.key(DOWN, true, 1, Controls::new());
        assert_eq!(s.selected(), Row::Scale);
        for _ in 0..2 { s.key(DOWN, true, 1, Controls::new()); }
        assert_eq!(s.selected(), Row::Second);
        for _ in 0..2 { s.key(DOWN, true, 1, Controls::new()); }
        assert_eq!((s.selected(), s.key(RIGHT, true, 1, Controls::new())), (Row::Other, Change::Other(1)));
        s.key(UP, true, 1, Controls::new());
        // Releases and other keys do nothing.
        assert_eq!(s.key(UP, false, 1, Controls::new()), Change::None);
        assert_eq!(s.key(0x04, true, 1, Controls::new()), Change::None);
        assert_eq!(s.selected(), Row::Second);
    }

    #[test]
    fn changes_follow_the_selected_row() {
        let mut s = Settings::new();
        assert_eq!(s.key(LEFT, true, 1, Controls::new()), Change::Layout(-1));
        for key in [RIGHT, ENTER, SPACE] {
            assert_eq!(s.key(key, true, 1, Controls::new()), Change::Layout(1));
        }
        s.key(DOWN, true, 1, Controls::new());
        assert_eq!(s.key(RIGHT, true, 1, Controls::new()), Change::Speed(2));
        assert_eq!(s.key(RIGHT, true, 2, Controls::new()), Change::Speed(3));
        assert_eq!(s.key(RIGHT, true, 3, Controls::new()), Change::Speed(1));
        assert_eq!(s.key(LEFT, true, 1, Controls::new()), Change::Speed(3));
        assert_eq!(s.key(ENTER, true, 3, Controls::new()), Change::Speed(1));
        // An unknown speed starts from the first.
        assert_eq!(s.key(RIGHT, true, 9, Controls::new()), Change::Speed(2));
    }

    #[test]
    fn the_text_marks_the_selection_and_shows_the_values() {
        let mut s = Settings::new();
        let t = text(&s, b"Turkish Q", 2);
        assert!(t.contains("WolfSettings"));
        assert!(t.contains("\x1b[7m> Keyboard layout  Turkish Q \x1b[m"), "{t:?}");
        assert!(t.contains("   Pointer speed    2x\r\n"), "{t:?}");
        s.key(DOWN, true, 2, Controls::new());
        let t = text(&s, b"US", 2);
        assert!(t.contains("   Keyboard layout  US\r\n"));
        assert!(t.contains("\x1b[7m> Pointer speed    2x \x1b[m"));
        // It starts by clearing the window, so a redraw replaces it.
        assert!(t.starts_with("\x1b[H\x1b[2J"));
    }

    #[test]
    fn values_go_to_the_file_and_come_back() {
        let mut out = [0u8; FILE_BYTES];
        for layout in 0..KeyLayout::COUNT {
            for speed in SPEEDS {
                let n = store(layouts(layout), speed, Controls::new(), 0, 0, [None; 2], &mut out);
                assert_eq!(load(&out[..n]), Stored { layout: Some(KeyLayout::at(layout)), other: None, speed: Some(speed), volume: Some(100), muted: Some(false), scale: None, zone: None, screens: [None; 2] });
            }
        }
        let n = store(layouts(1), 2, Controls::new(), 0, 0, [None; 2], &mut out);
        assert_eq!(&out[..n], b"layout=us\nspeed=2\nvolume=100\nmuted=0\n");
        let n = store(layouts(2), 3, Controls::new(), 0, 0, [None; 2], &mut out);
        assert_eq!(&out[..n], b"layout=de\nspeed=3\nvolume=100\nmuted=0\n");
        // The other layout, if it is not the US one it always was.
        let n = store((KeyLayout::TurkishQ, KeyLayout::find(b"ja").unwrap()), 1, Controls::new(), 0, 0, [None; 2], &mut out);
        assert!(out[..n].ends_with(b"\nother=ja\n"));
        assert_eq!(load(&out[..n]).other.map(KeyLayout::name), Some("Japanese"));
        // Written by hand: spaces, CRLF and other lines are fine.
        assert_eq!(load(b"# mine\r\n layout = tr-q \r\nspeed=3\r\n"), Stored { layout: Some(KeyLayout::at(0)), other: None, speed: Some(3), ..Stored::default() });
    }

    #[test]
    fn a_chosen_scale_is_shown_kept_and_checked() {
        let mut s = Settings::new();
        for _ in 0..4 { s.key(DOWN, true, 1, Controls::new()); }
        assert_eq!(s.key(RIGHT, true, 1, Controls::new()), Change::Scale(1));
        assert_eq!(s.key(LEFT, true, 1, Controls::new()), Change::Scale(-1));
        let shown = |scale| {
            let mut bytes = Vec::new();
            s.text((b"US", b"US"), 1, Controls::new(), scale, [Info::default(); SCREENS], &mut |b: &[u8]| bytes.extend_from_slice(b));
            String::from_utf8(bytes).unwrap()
        };
        assert!(shown(0).contains("> Interface scale  Auto \x1b[m"));
        assert!(shown(150).contains("> Interface scale  150% \x1b[m"));
        let mut out = [0u8; FILE_BYTES];
        let n = store(layouts(0), 3, Controls::new(), 400, 0, [None; 2], &mut out);
        assert_eq!(&out[..n], b"layout=tr-q\nspeed=3\nvolume=100\nmuted=0\nscale=400\n");
        assert_eq!(load(&out[..n]).scale, Some(400));
        for bad in [&b"scale=110"[..], b"scale=1000", b"scale=", b"scale=-1", b"scale=auto"] {
            assert_eq!(load(bad), Stored::default());
        }
        assert_eq!(load(b"scale=0").scale, Some(0));
    }

    #[test]
    fn a_damaged_file_changes_nothing_it_cannot_read() {
        assert_eq!(load(b""), Stored::default());
        assert_eq!(load(b"layout=dvorak\nspeed=9\nspeed=22\nspeed\n=us\n\xff\xfe"), Stored::default());
        assert_eq!(load(b"speed=2"), Stored { layout: None, speed: Some(2), ..Stored::default() });
        assert_ne!(stored_note(Some(true)), stored_note(Some(false)));
        assert!(stored_note(None).ends_with(FILE.as_bytes()));
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;
    use super::tests::layouts;
    #[test]
    fn persistent_audio_options_are_bounded_and_legacy_files_still_load() {
        let mut audio = Controls::new();
        audio.set_volume(35);
        audio.set_muted(true);
        let mut bytes = [0; FILE_BYTES];
        let n = store(layouts(1), 2, audio, 0, 0, [None; 2], &mut bytes);
        assert_eq!(load(&bytes[..n]), Stored { layout: Some(KeyLayout::at(1)), other: None, speed: Some(2), volume: Some(35), muted: Some(true), scale: None, zone: None, screens: [None; 2] });
        assert_eq!(load(b"volume=101\nvolume=-1\nmuted=2\nmic=allow\n"), Stored::default());
        assert_eq!(load(b"volume=0\nvolume=999\nmuted=1\n"), Stored { volume: Some(0), muted: Some(true), ..Stored::default() });
        let mut state = Settings::new();
        state.key(DOWN, true, 1, audio);
        state.key(DOWN, true, 1, audio);
        assert_eq!(state.key(LEFT, true, 1, audio), Change::Volume(30));
        audio.set_volume(0);
        assert_eq!(state.key(LEFT, true, 1, audio), Change::Volume(0));
        state.key(DOWN, true, 1, audio);
        assert_eq!(state.key(RIGHT, true, 1, audio), Change::Mute(false));
    }

    #[test]
    fn a_time_zone_is_kept_and_the_longest_file_fits() {
        let mut out = [0u8; FILE_BYTES];
        let n = store((KeyLayout::TurkishQ, KeyLayout::find(b"us-intl").unwrap()), 3, Controls::new(), 400, -570, [Some(Some((7680, 4320))); 2], &mut out);
        assert_eq!(&out[..n], b"layout=tr-q\nspeed=3\nvolume=100\nmuted=0\nscale=400\nzone=-09:30\nother=us-intl\nscreen=7680x4320\nscreen2=7680x4320\n");
        assert_eq!(load(&out[..n]).zone, Some(-570));
        assert_eq!(load(b"zone=+3\nzone=+15:00\n").zone, None);
    }

    #[test]
    fn screen_sizes_are_shown_stepped_and_kept() {
        let mut out = [0u8; FILE_BYTES];
        let n = store(layouts(1), 1, Controls::new(), 0, 0, [None, Some(None)], &mut out);
        assert_eq!(&out[..n], b"layout=us\nspeed=1\nvolume=100\nmuted=0\nscreen2=off\n");
        assert_eq!(load(&out[..n]).screens, [None, Some(None)]);
        assert_eq!(load(b"screen=1920x1080\nscreen2=640x480").screens, [Some(Some((1920, 1080))), Some(Some((640, 480)))]);
        assert_eq!(load(b"screen=off\nscreen=big\nscreen2=\nscreen3=640x480").screens, [None; 2]);
        let mut s = Settings::new();
        for _ in 0..5 { s.key(DOWN, true, 1, Controls::new()); }
        assert_eq!(s.key(RIGHT, true, 1, Controls::new()), Change::Screen(0, 1));
        let shown = |s: &Settings, screens| {
            let mut bytes = Vec::new();
            s.text((b"US", b"US"), 1, Controls::new(), 0, screens, &mut |b: &[u8]| bytes.extend_from_slice(b));
            String::from_utf8(bytes).unwrap()
        };
        let on = Info { size: Some((1920, 1080)), offered: 0x7f, millimetres: None };
        let t = shown(&s, [on, Info { size: None, ..on }]);
        assert!(t.contains("> Screen size      1920x1080 \x1b[m") && t.contains("   Second screen    Off\r\n"), "{t:?}");
        s.key(DOWN, true, 1, Controls::new());
        assert_eq!(s.key(LEFT, true, 1, Controls::new()), Change::Screen(1, -1));
        let t = shown(&s, [Info { offered: 0, ..on }, Info::default()]);
        assert!(t.contains("Screen size      1920x1080 (fixed)\r\n") && t.contains("> Second screen    None \x1b[m"), "{t:?}");
    }
}
