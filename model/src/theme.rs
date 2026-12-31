//! The colours the desktop is drawn with (ADR-0496, ADR-0620): dark, light,
//! or with all of them far apart (ADR-0458), and the one that stands out.
//! Every part of the desktop, and what programs of other systems are drawn
//! with, takes its colours from here.

use crate::paint::shape::Scenery;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// High contrast.
    Strong,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::Strong];

    /// The least contrast text in a window of cells has with its ground, in
    /// tenths. Programs choose colours for a dark one.
    pub const fn least(self) -> u32 {
        match self {
            Self::Dark => 0,
            // What WCAG 2 asks for at its middle and at its highest level.
            Self::Light => 45,
            Self::Strong => 70,
        }
    }

    pub const fn tokens(self) -> &'static Tokens {
        match self {
            Self::Dark => &NIGHT,
            Self::Light => &DAY,
            Self::Strong => &STRONG,
        }
    }
}

/// The colour of what is chosen, on or in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    /// A wolf's eye.
    #[default]
    Amber,
    Frost,
    Pine,
    Dusk,
    Berry,
    Stone,
}

impl Accent {
    pub const ALL: [Self; 6] = [Self::Amber, Self::Frost, Self::Pine, Self::Dusk, Self::Berry, Self::Stone];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Amber => "amber",
            Self::Frost => "frost",
            Self::Pine => "pine",
            Self::Dusk => "dusk",
            Self::Berry => "berry",
            Self::Stone => "stone",
        }
    }

    pub fn find(name: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|accent| accent.name().as_bytes() == name)
    }

    pub fn step(self, step: i8) -> Self {
        Self::ALL[(self as isize + isize::from(step)).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    /// The colour, and the ink that is read on it.
    pub const fn colours(self, theme: Theme) -> (u32, u32) {
        let (dark, light) = match self {
            Self::Amber => (0xfff5_a742, 0xff96_5200),
            Self::Frost => (0xff6f_b4ff, 0xff1f_5fb8),
            Self::Pine => (0xff57_cf98, 0xff11_7048),
            Self::Dusk => (0xffb5_9cff, 0xff65_44c2),
            Self::Berry => (0xffff_8aa8, 0xffb3_2a57),
            Self::Stone => (0xffa9_b8cc, 0xff4a_5a70),
        };
        match theme {
            Theme::Dark => (dark, 0xff12_1722),
            Theme::Light => (light, 0xffff_ffff),
            Theme::Strong => (0xffff_ff00, 0xff00_0000),
        }
    }
}

/// What a theme is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    /// The bars, a window's body, what stands on it, and what is let into it.
    pub bar: u32,
    pub surface: u32,
    pub raised: u32,
    pub sunk: u32,
    /// Around and between them.
    pub line: u32,
    /// Text, and text that matters less.
    pub ink: u32,
    pub soft: u32,
    /// What ends or loses something, and the ink on it.
    pub danger: (u32, u32),
    /// A window's shadow.
    pub shadow: u32,
    /// What is behind all windows, where it is plain.
    pub ground: u32,
    pub land: Scenery,
}

const NIGHT: Tokens = Tokens {
    bar: 0xff12_1824,
    surface: 0xff18_1f2c,
    raised: 0xff24_2d3e,
    sunk: 0xff10_151f,
    line: 0xff3a_465a,
    ink: 0xffeb_f0f7,
    soft: 0xffa9_b5c8,
    danger: (0xffc9_3a3a, 0xffff_ffff),
    shadow: 0xa004_070d,
    ground: 0xff1b_2433,
    land: Scenery {
        sky: (0xff0a_1020, 0xff34_4264), glow: 0x7a3f_b9a4, moon: 0xf0fb_e6c4,
        ridges: [0xff25_3049, 0xff1a_2337, 0xff10_1725], stars: true,
    },
};

const DAY: Tokens = Tokens {
    bar: 0xffed_f1f6,
    surface: 0xfff8_fafc,
    raised: 0xffe6_ebf2,
    sunk: 0xffee_f2f7,
    line: 0xffb9_c4d3,
    ink: 0xff17_1f2c,
    soft: 0xff4b_576a,
    danger: (0xffb8_3232, 0xffff_ffff),
    shadow: 0x5a1c_2a40,
    ground: 0xffb9_cbe0,
    land: Scenery {
        sky: (0xff8f_b6e0, 0xfff3_e3cf), glow: 0x6aff_e9c4, moon: 0xd8ff_f8e6,
        ridges: [0xffa9_bdd2, 0xff8a_a5b8, 0xff6c_8b94], stars: false,
    },
};

const STRONG: Tokens = Tokens {
    bar: 0xff00_0000,
    surface: 0xff00_0000,
    raised: 0xff00_0000,
    sunk: 0xff00_0000,
    line: 0xffff_ffff,
    ink: 0xffff_ffff,
    soft: 0xffff_ffff,
    danger: (0xffff_ffff, 0xff00_0000),
    shadow: 0,
    ground: 0xff00_0000,
    land: Scenery { sky: (0xff00_0000, 0xff00_0000), glow: 0, moon: 0, ridges: [0xff00_0000; 3], stars: false },
};

/// How the desktop is drawn: the colours, and whether what costs time to
/// draw is left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub theme: Theme,
    pub accent: Accent,
    /// No shadows, nothing seen through and nothing drawn behind the
    /// windows: for slow machines, and for who finds it easier.
    pub plain: bool,
}

/// How far a window's shadow reaches past it, how much lower it is, and all
/// that takes: what has to be painted again around a window that moves.
pub const SHADOW: (u32, i32) = (16, 4);
pub const SHADOW_REACH: u32 = SHADOW.0 + SHADOW.1 as u32 + 2;

impl Style {
    pub const fn of(theme: Theme) -> Self {
        Self { theme, accent: Accent::Amber, plain: false }
    }

    pub const fn tokens(self) -> &'static Tokens {
        self.theme.tokens()
    }

    /// What stands out.
    pub const fn accent(self) -> u32 {
        self.accent.colours(self.theme).0
    }

    /// The ink on it.
    pub const fn on_accent(self) -> u32 {
        self.accent.colours(self.theme).1
    }

    /// Whether only plain lines and grounds are drawn, for high contrast.
    pub const fn strong(self) -> bool {
        matches!(self.theme, Theme::Strong)
    }

    /// Whether shadows are drawn and things are seen through.
    pub const fn rich(self) -> bool {
        !self.plain && !self.strong()
    }

    /// How round the corners of windows are, and of what is in them.
    pub const fn corner(self) -> u32 {
        if self.strong() { 0 } else { 9 }
    }

    pub const fn inner(self) -> u32 {
        if self.strong() { 0 } else { 6 }
    }

    /// The ground of the bars and the panel: what is behind shows a little.
    pub const fn glass(self) -> u32 {
        let bar = self.tokens().bar;
        if self.rich() { crate::paint::shape::clear(bar, 0xdc) } else { bar }
    }

    /// The same colour with some of the accent in it: what the pointer is on
    /// and what is open.
    pub fn tinted(self, ground: u32, part: u32) -> u32 {
        if self.strong() { ground } else { crate::paint::shape::between(ground, self.accent(), part) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ease::contrast;

    #[test]
    fn all_text_can_be_read_on_every_ground_it_stands_on() {
        for theme in Theme::ALL {
            let t = theme.tokens();
            let least = if theme == Theme::Strong { 70 } else { 45 };
            for ground in [t.bar, t.surface, t.raised, t.sunk] {
                for ink in [t.ink, t.soft] {
                    assert!(contrast(ink, ground) >= least, "{theme:?} {ink:x} {ground:x} {}", contrast(ink, ground));
                }
            }
            assert!(contrast(t.danger.0, t.danger.1) >= least);
            for accent in Accent::ALL {
                let style = Style { theme, accent, plain: false };
                assert!(contrast(style.accent(), style.on_accent()) >= least, "{theme:?} {accent:?}");
                // Lines and signs in it are told from what is behind them.
                for ground in [t.bar, t.surface, t.raised, t.sunk] {
                    assert!(contrast(style.accent(), ground) >= least, "{theme:?} {accent:?} {ground:x} {}", contrast(style.accent(), ground));
                }
                // Text stays readable where some of it is mixed in.
                for ground in [t.bar, t.surface, t.raised] {
                    assert!(contrast(t.ink, style.tinted(ground, 48)) >= least, "{theme:?} {accent:?}");
                }
            }
        }
    }

    #[test]
    fn high_contrast_and_plain_ones_have_nothing_to_see_through() {
        for style in [Style::of(Theme::Strong), Style { plain: true, ..Style::default() }] {
            assert_eq!(style.glass() >> 24, 0xff);
            assert!(!style.rich());
        }
        assert!(Style::default().glass() >> 24 < 0xff);
        assert_eq!((Style::of(Theme::Strong).corner(), Style::of(Theme::Strong).inner()), (0, 0));
    }

    #[test]
    fn accents_have_names_and_an_order() {
        for (n, accent) in Accent::ALL.into_iter().enumerate() {
            assert_eq!(Accent::find(accent.name().as_bytes()), Some(accent));
            assert_eq!(accent.step(1), Accent::ALL[(n + 1) % Accent::ALL.len()]);
            assert_eq!(accent.step(1).step(-1), accent);
            for theme in [Theme::Dark, Theme::Light] {
                assert!(Accent::ALL[n + 1..].iter().all(|other| other.colours(theme) != accent.colours(theme)));
            }
        }
        assert_eq!(Accent::find(b"blue"), None);
    }
}
