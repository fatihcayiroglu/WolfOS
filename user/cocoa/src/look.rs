//! The colours AppKit's controls are drawn with: its own light ones, or those of the
//! desktop (ADR-0629).
//!
//! A program is only drawn dark where macOS would do so: one that was made for a system
//! that has a dark look, and does not say that it cannot have it. Others write black on
//! grounds they believe to be light.

/// What a colour is for. As a number it can be nothing a program could mean.
pub const FIRST: u32 = 0x0100_0000;
macro_rules! tokens {
    ($($name:ident $usual:literal $dark:expr;)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types, reason = "they are named as the constants are")]
        #[repr(u32)]
        enum Number { $($name),* }
        $(pub const $name: u32 = FIRST + Number::$name as u32;)*
        const USUAL: &[u32] = &[$($usual),*];
        const DARK: &[fn(&Desk) -> u32] = &[$($dark),*];
    };
}

/// The desktop's colours, 0xRRGGBB.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Desk {
    pub ground: u32,
    pub field: u32,
    pub button: u32,
    pub other: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub text: u32,
    pub dim: u32,
}

/// `part` of 255 of `over` on `under`.
fn mixed(over: u32, under: u32, part: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, shift| all | ((over >> shift & 255) * part + (under >> shift & 255) * (255 - part) + 127) / 255 << shift)
}

tokens! {
    TEXT 0x1d1f24 |d| d.text;
    QUIET 0x666b75 |d| d.dim;
    FAINT 0xa0a5ae |d| mixed(d.dim, d.ground, 150);
    FIELD 0xffffff |d| d.field;
    WINDOW 0xeceef2 |d| d.ground;
    BUTTON 0xfdfdfe |d| d.button;
    EDGE 0xb4bac4 |d| mixed(d.dim, d.ground, 80);
    GRID 0xd6d9df |d| mixed(d.dim, d.ground, 48);
    ACCENT 0x2f6fed |d| d.accent;
    CHOSEN 0xb5d0ff |d| mixed(d.accent, d.field, 90);
    STRIPE 0xf3f5f8 |d| mixed(d.button, d.field, 90);
    // On the accent, and the accent pressed.
    ON 0xffffff |d| d.on_accent;
    PRESSED 0x2458c4 |d| mixed(d.accent, d.ground, 200);
    // A button pressed, and one that cannot be.
    DOWN 0xdfe3ea |d| d.other;
    DULL 0xf2f3f6 |d| mixed(d.button, d.ground, 120);
    // What something moves along, and what moves.
    TRACK 0xc9ced7 |d| d.other;
    KNOB 0xffffff |d| d.text;
    KNOB_DOWN 0xe9ecf2 |d| d.dim;
    // Chosen where the keys do not go.
    RESTING 0xd3d7de |d| d.other;
    // Bars, and what opens over a window.
    BAR 0xf5f6f9 |d| d.button;
    BAR_DOWN 0xe3e6ec |d| d.other;
    LIST 0xfafbfc |d| d.button;
}
pub const COUNT: usize = USUAL.len();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum How {
    /// As it is on macOS.
    Own,
    /// Light, with the desktop's accent.
    Light { accent: u32, on: u32 },
    /// All of it the desktop's, whether that is light or dark.
    Desk(Desk),
}

/// What the file `/etc/wolfos/look` says (`theme` of WolfLinux).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Told {
    pub dark: bool,
    pub strong: bool,
    pub desk: Desk,
    pub light_accent: u32,
}
impl Told {
    pub fn read(text: &str) -> Option<Self> {
        let find = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
        let colour = |name: &str| u32::from_str_radix(find(name)?.strip_prefix('#')?, 16).ok().filter(|&c| c < FIRST);
        let desk = Desk {
            ground: colour("ground")?, field: colour("field")?, button: colour("button")?, other: colour("other")?,
            accent: colour("accent")?, on_accent: colour("on_accent")?, text: colour("text")?, dim: colour("dim")?,
        };
        Some(Self { dark: find("dark")? == "1", strong: find("strong")? == "1", desk, light_accent: colour("light_accent")? })
    }
    /// How a program is drawn that follows the desktop's look, or that is always light.
    pub fn how(&self, follows: bool) -> How {
        if follows { How::Desk(self.desk) } else { How::Light { accent: self.light_accent, on: 0xffffff } }
    }
}

impl How {
    /// The colour of `what`, which may be one already: 0xRRGGBB.
    pub fn colour(&self, what: u32) -> u32 {
        let Some(n) = what.checked_sub(FIRST).map(|n| n as usize).filter(|&n| n < COUNT) else { return what };
        match self {
            Self::Desk(desk) => DARK[n](desk),
            Self::Light { accent, on } => match what {
                ACCENT => *accent,
                ON => *on,
                PRESSED => mixed(0, *accent, 60),
                CHOSEN => mixed(*accent, 0xffffff, 80),
                _ => USUAL[n],
            },
            Self::Own => USUAL[n],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIGHT: Desk = Desk { ground: 0x181f2c, field: 0x10151f, button: 0x242d3e, other: 0x344056, accent: 0xf5a742, on_accent: 0x121722, text: 0xebf0f7, dim: 0xa9b5c8 };
    const STRONG: Desk = Desk { ground: 0, field: 0, button: 0, other: 0, accent: 0xffff00, on_accent: 0, text: 0xffffff, dim: 0xffffff };

    fn light(colour: u32) -> u32 {
        (colour >> 16 & 255) * 2 + (colour >> 8 & 255) * 7 + (colour & 255)
    }

    #[test]
    fn a_colour_of_the_program_stays() {
        for how in [How::Own, How::Light { accent: 0x965200, on: 0xffffff }, How::Desk(NIGHT)] {
            assert_eq!([0, 0xffffff, 0x2f6fed, FIRST + COUNT as u32].map(|c| how.colour(c)), [0, 0xffffff, 0x2f6fed, FIRST + COUNT as u32]);
        }
    }

    #[test]
    fn what_the_desktop_says_is_read() {
        let text = "dark=1\nstrong=0\nstill=0\nsize=100\nground=#181f2c\nfield=#10151f\nbutton=#242d3e\nother=#344056\naccent=#f5a742\non_accent=#121722\ntext=#ebf0f7\ndim=#a9b5c8\nlight_accent=#965200\n";
        let told = Told::read(text).unwrap();
        assert_eq!(told, Told { dark: true, strong: false, desk: NIGHT, light_accent: 0x965200 });
        assert_eq!((told.how(true), told.how(false)), (How::Desk(NIGHT), How::Light { accent: 0x965200, on: 0xffffff }));
        assert_eq!([Told::read(""), Told::read(&text[..100]), Told::read(&text.replace("#a9b5c8", "blue"))], [None; 3]);
    }

    #[test]
    fn what_is_read_is_far_from_what_is_under_it() {
        let least = |how: How, by: u32| {
            for (over, under) in [(TEXT, WINDOW), (TEXT, FIELD), (TEXT, BUTTON), (TEXT, STRIPE), (TEXT, LIST), (TEXT, BAR), (ON, ACCENT), (QUIET, WINDOW), (TEXT, CHOSEN), (TEXT, RESTING), (TEXT, DOWN)] {
                let (over, under) = (how.colour(over), how.colour(under));
                assert!(light(over).abs_diff(light(under)) > by, "{how:?} {over:06x} {under:06x}");
            }
        };
        least(How::Own, 800);
        least(How::Light { accent: 0x965200, on: 0xffffff }, 800);
        least(How::Desk(NIGHT), 800);
        least(How::Desk(STRONG), 1200);
        assert_eq!((How::Desk(NIGHT).colour(WINDOW), How::Light { accent: 0x965200, on: 0xffffff }.colour(WINDOW)), (0x181f2c, 0xeceef2));
    }
}
