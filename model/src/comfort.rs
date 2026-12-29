//! What makes the desktop fit more people (ADR-0500): keys that have to be
//! held or don't count twice, the pointer's colour, colours moved to where
//! they can be told apart, and how one is alerted to a notice.

use crate::ease::Event;

/// Settings that are one of a few, with the name each is kept and typed by.
macro_rules! choice {
    ($(#[$about:meta])* $name:ident { $($(#[$line:meta])* $one:ident = $text:literal,)+ }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub enum $name {
            #[default]
            $($(#[$line])* $one,)+
        }

        impl $name {
            pub const ALL: &'static [(Self, &'static str)] = &[$((Self::$one, $text),)+];

            pub fn name(self) -> &'static str {
                Self::ALL[self as usize].1
            }

            pub fn find(name: &[u8]) -> Option<Self> {
                Self::ALL.iter().find(|(_, own)| own.as_bytes() == name).map(|&(one, _)| one)
            }

            pub fn step(self, step: i8) -> Self {
                Self::ALL[(self as isize + isize::from(step)).rem_euclid(Self::ALL.len() as isize) as usize].0
            }
        }
    };
}

choice! {
    /// The pointer's colour.
    Ink {
        White = "white",
        Black = "black",
        Yellow = "yellow",
        Green = "green",
        Pink = "pink",
    }
}

impl Ink {
    /// Its fill and its edge, far apart so that one of them is seen on any
    /// ground.
    pub const fn colours(self) -> (u32, u32) {
        const BLACK: u32 = 0xff00_0000;
        match self {
            Self::White => (0xffff_ffff, BLACK),
            Self::Black => (BLACK, 0xffff_ffff),
            Self::Yellow => (0xffff_e600, BLACK),
            Self::Green => (0xff2e_e65c, BLACK),
            Self::Pink => (0xffff_66d9, BLACK),
        }
    }
}

choice! {
    /// What is done to every colour on the screens.
    Filter {
        Plain = "off",
        /// For who sees no red, no green or no blue: what of a colour they
        /// don't see is added to what they do.
        Red = "red",
        Green = "green",
        Blue = "blue",
        /// No colours at all.
        Grey = "grey",
    }
}

choice! {
    /// How the edges of letters are smoothed (ADR-0503): by whole pixels, or by
    /// the stripes of red, green and blue a flat screen's pixels are made of,
    /// in the order they stand.
    Edges {
        Grey = "grey",
        Rgb = "rgb",
        Bgr = "bgr",
    }
}

impl Edges {
    /// The same on a screen that stands upside down, or on its side, where
    /// the stripes lie across.
    pub const fn turned(self, turn: crate::screen_setup::Turn) -> Self {
        use crate::screen_setup::Turn;
        match (turn, self) {
            (Turn::None, _) => self,
            (Turn::Half, Self::Rgb) => Self::Bgr,
            (Turn::Half, Self::Bgr) => Self::Rgb,
            _ => Self::Grey,
        }
    }
}

/// How much of red, green and blue goes into each, in 1024ths.
type Matrix = [[i32; 3]; 3];

impl Filter {
    /// Every row's sum is 1024, so greys stay what they are. Those for red,
    /// green and blue are I + E (I - S): S is how such an eye sees (Machado,
    /// Oliveira and Fernandes, 2009), and E what is moved where.
    const fn matrix(self) -> Option<Matrix> {
        Some(match self {
            Self::Plain => return None,
            Self::Red => [[1024, 0, 0], [490, 489, 45], [612, -705, 1117]],
            Self::Green => [[1024, 0, 0], [167, 742, 115], [466, -661, 1219]],
            Self::Blue => [[759, -417, 682], [77, 599, 348], [0, 0, 1024]],
            Self::Grey => [[218, 732, 74]; 3],
        })
    }

    pub fn apply(self, pixels: &mut [u32]) {
        let Some(matrix) = self.matrix() else { return };
        // Most pixels are as the one before.
        let mut last = (0xff00_0000, 0xff00_0000);
        for pixel in pixels {
            if *pixel != last.0 {
                last = (*pixel, through(&matrix, *pixel));
            }
            *pixel = last.1;
        }
    }
}

fn through(matrix: &Matrix, colour: u32) -> u32 {
    let [alpha, rgb @ ..] = colour.to_be_bytes();
    let [r, g, b] = matrix.map(|row| {
        let sum: i32 = row.iter().zip(rgb).map(|(share, channel)| share * i32::from(channel)).sum();
        ((sum + 512) >> 10).clamp(0, 255) as u8
    });
    u32::from_be_bytes([alpha, r, g, b])
}

choice! {
    /// What tells that a notice came, but for its line in the status bar.
    Alert {
        Line = "off",
        Flash = "flash",
        Sound = "sound",
        Both = "both",
    }
}

impl Alert {
    /// Whether the screen's edge lights up, and whether there is a sound.
    /// Where none can be heard it lights up instead.
    pub const fn does(self, heard: bool) -> (bool, bool) {
        match self {
            Self::Line => (false, false),
            Self::Flash => (true, false),
            Self::Sound => (!heard, heard),
            Self::Both => (true, heard),
        }
    }
}

/// How long a key has to be held until it counts, or how soon after itself it
/// does not count again, in milliseconds; 0 is off.
pub const PAUSES: [u16; 4] = [0, 300, 600, 900];

/// Whether an event of the keyboard counts. Times are in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// Counted as down.
    down: [u64; 4],
    /// Held, but not for long enough yet, and since when.
    waiting: Option<(u16, u64)>,
    /// Pressed again too soon: not counted until it is let go.
    ignored: Option<u16>,
    /// The last one let go, and when.
    last: Option<(u16, u64)>,
}

impl Patience {
    pub const NEW: Self = Self { down: [0; 4], waiting: None, ignored: None, last: None };

    fn place(usage: u16) -> (usize, u64) {
        (usize::from(usage >> 6) & 3, 1 << (usage & 63))
    }

    /// The event to go on with now, if there is one.
    pub fn feed(&mut self, (slow, bounce): (u16, u16), now: u64, (usage, down): Event) -> Option<Event> {
        let (word, bit) = Self::place(usage);
        if !down {
            if self.waiting.is_some_and(|(key, _)| key == usage) {
                self.waiting = None;
                return None;
            }
            self.last = Some((usage, now));
            if self.ignored == Some(usage) {
                self.ignored = None;
                return None;
            }
            self.down[word] &= !bit;
            // Also one whose press was before the setting.
            return Some((usage, false));
        }
        // The keyboard repeats what is held.
        if self.down[word] & bit != 0 {
            return Some((usage, true));
        }
        if self.ignored == Some(usage) || self.waiting.is_some_and(|(key, _)| key == usage) {
            return None;
        }
        if self.last.is_some_and(|(key, when)| key == usage && now < when + u64::from(bounce)) {
            self.ignored = Some(usage);
            return None;
        }
        if slow > 0 {
            self.waiting = Some((usage, now));
            return None;
        }
        self.down[word] |= bit;
        Some((usage, true))
    }

    /// When the key held now will have been held for long enough.
    pub fn until(&self, slow: u16) -> Option<u64> {
        self.waiting.map(|(_, since)| since + u64::from(slow))
    }

    /// The key that has been held for long enough by now.
    pub fn due(&mut self, slow: u16, now: u64) -> Option<Event> {
        self.until(slow).filter(|&until| now >= until)?;
        let (usage, _) = self.waiting?;
        let (word, bit) = Self::place(usage);
        self.waiting = None;
        self.down[word] |= bit;
        Some((usage, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ease::contrast;

    #[test]
    fn names_are_found_again() {
        for &(ink, name) in Ink::ALL {
            assert_eq!((Ink::find(name.as_bytes()), ink.name()), (Some(ink), name));
            let (fill, edge) = ink.colours();
            assert!(contrast(fill, edge) >= 70, "{name}");
        }
        assert_eq!((Filter::Plain.step(-1), Filter::Grey.step(1), Filter::find(b"none")), (Filter::Grey, Filter::Plain, None));
        assert_eq!((Alert::Sound.does(true), Alert::Sound.does(false), Alert::Both.does(false)), ((false, true), (true, false), (true, false)));
    }

    /// How an eye without one of the three sees a colour.
    fn seen(filter: Filter, colour: u32) -> [i32; 3] {
        let matrix = match filter {
            Filter::Red => [[156, 1078, -210], [117, 805, 102], [-4, -49, 1077]],
            Filter::Green => [[376, 881, -233], [286, 689, 49], [-12, 44, 992]],
            _ => [[1286, -79, -183], [-80, 953, 151], [5, 708, 311]],
        };
        let [_, rgb @ ..] = through(&matrix, colour).to_be_bytes();
        rgb.map(i32::from)
    }

    #[test]
    fn colours_that_look_the_same_are_moved_apart() {
        for (filter, a, b) in [
            (Filter::Red, 0xffc0_4040, 0xff60_6040), (Filter::Green, 0xffc0_6040, 0xff80_8040), (Filter::Green, 0xffd0_3030, 0xff5a_7a30),
            (Filter::Blue, 0xff40_80c0, 0xff40_a070),
        ] {
            let apart = |a, b| {
                let (a, b) = (seen(filter, a), seen(filter, b));
                (0..3).map(|n| (a[n] - b[n]).pow(2)).sum::<i32>()
            };
            let mut moved = [a, b];
            filter.apply(&mut moved);
            assert!(apart(moved[0], moved[1]) > 2 * apart(a, b), "{filter:?} {a:x} {b:x}: {} {}", apart(a, b), apart(moved[0], moved[1]));
        }
    }

    #[test]
    fn greys_stay_and_no_filter_does_nothing() {
        for &(filter, _) in Filter::ALL {
            let greys: Vec<u32> = (0..256).map(|n| 0xff00_0000 | n * 0x01_0101).collect();
            let mut after = greys.clone();
            filter.apply(&mut after);
            assert_eq!(after, greys, "{filter:?}");
        }
        let mut colours = [0xffd9_904a, 0xffd9_904a, 0xff00_ff00];
        Filter::Plain.apply(&mut colours);
        assert_eq!(colours, [0xffd9_904a, 0xffd9_904a, 0xff00_ff00]);
        Filter::Grey.apply(&mut colours);
        assert!(colours.iter().all(|c| { let [_, r, g, b] = c.to_be_bytes(); r == g && g == b }));
    }

    const A: u16 = 4;
    const B: u16 = 5;

    #[test]
    fn a_key_counts_once_it_was_held() {
        let (mut keys, slow) = (Patience::NEW, (300, 0));
        assert_eq!((keys.feed(slow, 0, (A, true)), keys.due(300, 299), keys.feed(slow, 299, (A, false))), (None, None, None));
        assert_eq!(keys.due(300, 9999), None);
        assert_eq!((keys.feed(slow, 1000, (A, true)), keys.feed(slow, 1250, (A, true)), keys.due(300, 1300)), (None, None, Some((A, true))));
        // Held on it is repeated, and let go once.
        assert_eq!((keys.feed(slow, 1400, (A, true)), keys.feed(slow, 1500, (A, false))), (Some((A, true)), Some((A, false))));
        // Another pressed meanwhile is the one that counts.
        keys.feed(slow, 2000, (A, true));
        keys.feed(slow, 2200, (B, true));
        assert_eq!((keys.due(300, 2400), keys.due(300, 2500)), (None, Some((B, true))));
    }

    #[test]
    fn a_key_that_bounces_counts_once() {
        let (mut keys, bounce) = (Patience::NEW, (0, 300));
        assert_eq!((keys.feed(bounce, 0, (A, true)), keys.feed(bounce, 50, (A, false))), (Some((A, true)), Some((A, false))));
        assert_eq!((keys.feed(bounce, 100, (A, true)), keys.feed(bounce, 900, (A, true)), keys.feed(bounce, 950, (A, false))), (None, None, None));
        assert_eq!(keys.feed(bounce, 1000, (B, true)), Some((B, true)));
        assert_eq!(keys.feed(bounce, 1100, (A, true)), None);
        keys.feed(bounce, 1150, (A, false));
        assert_eq!(keys.feed(bounce, 1450, (A, true)), Some((A, true)));
        // Without either all goes through, and so does the end of a press
        // from before.
        let mut keys = Patience::NEW;
        for event in [(A, true), (A, false), (A, true), (B, false), (0xe1, true), (0xe1, false)] {
            assert_eq!(keys.feed((0, 0), 7, event), Some(event));
        }
    }
}
