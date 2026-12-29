//! How the desktop looks (ADR-0505), so that a program's window can look the
//! same: dark, light or in high contrast, how large text is, and whether
//! things should keep still.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// Colours as far apart as they get, and edges around what can be used.
    Strong,
}

/// What the desktop looks like until an `EV_LOOK` says otherwise.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Look {
    pub theme: Theme,
    /// Nothing should move by itself.
    pub still: bool,
    /// How large the person wants text, in percent.
    pub text: u16,
}

impl Default for Look {
    fn default() -> Self {
        Self { theme: Theme::Dark, still: false, text: 100 }
    }
}

/// Colours that can be read on each other, 0xAARRGGBB: `text` on `ground`,
/// `field`, `button` and `other`; `dim` on the first two; `on_accent` on
/// `accent`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Colours {
    pub ground: u32,
    /// Where something is written or shown.
    pub field: u32,
    pub button: u32,
    /// Buttons apart from the rest.
    pub other: u32,
    /// The one that matters most.
    pub accent: u32,
    pub text: u32,
    /// Less important text.
    pub dim: u32,
    pub on_accent: u32,
}

impl Look {
    /// What an `EV_LOOK` with this code and x says.
    pub const fn told(code: u16, text: i16) -> Self {
        let theme = match code & 3 {
            1 => Theme::Light,
            2 => Theme::Strong,
            _ => Theme::Dark,
        };
        Self { theme, still: code & 4 != 0, text: if text > 0 { text as u16 } else { 100 } }
    }

    pub const fn colours(self) -> Colours {
        match self.theme {
            Theme::Dark => Colours {
                ground: 0xff1e_2430, field: 0xff11_151d, button: 0xff33_3d50, other: 0xff3f_4f6e,
                accent: 0xffd9_904a, text: 0xfff0_f0f0, dim: 0xff93_a0b8, on_accent: 0xff11_151d,
            },
            Theme::Light => Colours {
                ground: 0xffe9_edf2, field: 0xffff_ffff, button: 0xffd3_dae4, other: 0xffb9_c6d8,
                accent: 0xff1b_4f8c, text: 0xff1d_222a, dim: 0xff4e_5663, on_accent: 0xffff_ffff,
            },
            Theme::Strong => Colours {
                ground: 0xff00_0000, field: 0xff00_0000, button: 0xff00_0000, other: 0xff00_0000,
                accent: 0xffff_ff00, text: 0xffff_ffff, dim: 0xffff_ffff, on_accent: 0xff00_0000,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast of two colours, times ten.
    fn contrast(a: u32, b: u32) -> u32 {
        let light = |colour: u32| -> f64 {
            [(16, 0.2126), (8, 0.7152), (0, 0.0722)].iter().map(|&(shift, share)| {
                let part = f64::from(colour >> shift & 0xff) / 255.0;
                share * if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
            }).sum()
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        (a.max(b) / a.min(b) * 10.0) as u32
    }

    #[test]
    fn what_is_read_stands_out_in_every_theme() {
        for (theme, least) in [(Theme::Dark, 45), (Theme::Light, 45), (Theme::Strong, 150)] {
            let c = Look { theme, ..Look::default() }.colours();
            for (over, under) in [
                (c.text, c.ground), (c.text, c.field), (c.text, c.button), (c.text, c.other), (c.dim, c.ground), (c.dim, c.field), (c.on_accent, c.accent),
            ] {
                assert!(contrast(over, under) >= least, "{theme:?} {over:x} on {under:x}: {}", contrast(over, under));
            }
        }
    }

    #[test]
    fn an_event_says_the_look() {
        assert_eq!(Look::told(0, 100), Look::default());
        assert_eq!(Look::told(1 | 4, 150), Look { theme: Theme::Light, still: true, text: 150 });
        assert_eq!(Look::told(2, 0), Look { theme: Theme::Strong, still: false, text: 100 });
    }
}
