//! What the common controls are drawn with, in the colours of the desktop (ADR-0629).
//!
//! As on Windows, a light ground stays light: programs write in black without asking.
//! Only what is chosen has the person's accent, and with high contrast every colour of
//! the system is another, which is what Windows does then too.

use crate::draw::mixed;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dress {
    /// The accent and the ink on it, 0xRRGGBB.
    pub accent: u32,
    pub on: u32,
    pub strong: bool,
}

/// GetSysColor's colours by COLOR_*, 0xBBGGRR.
type System = [u32; 31];
const USUAL: System = [
    0xc8c8c8, 0x000000, 0xd1b499, 0xdbcdbf, 0xf0f0f0, 0xffffff, 0x646464, 0x000000, 0x000000, 0x000000, 0xb4b4b4, 0xfcf7f4, 0xababab, 0xd77800,
    0xffffff, 0xf0f0f0, 0xa0a0a0, 0x6d6d6d, 0x000000, 0x000000, 0xffffff, 0x696969, 0xe3e3e3, 0x000000, 0xe1ffff, 0xffffff, 0xcc6600, 0xead1b9,
    0xf2e4d7, 0xd77800, 0xf0f0f0,
];
const fn turned(colour: u32) -> u32 {
    (colour & 0xff) << 16 | colour & 0xff00 | colour >> 16 & 0xff
}

impl Dress {
    /// As Windows has it: nothing is another colour.
    pub const WINDOWS: Self = Self { accent: 0x0078d7, on: 0xffffff, strong: false };

    pub fn system(&self) -> System {
        let mut all = USUAL;
        if *self == Self::WINDOWS {
            return all;
        }
        let (accent, on) = (turned(self.accent), turned(self.on));
        if self.strong {
            const WHITE: u32 = 0xffffff;
            all = [0; 31];
            // Text and frames.
            for n in [6, 7, 8, 9, 10, 11, 16, 18, 19, 20, 21, 22, 23, 25] {
                all[n] = WHITE;
            }
            // What cannot be used is green, as in Windows' own.
            all[17] = turned(0x3ff23f);
        }
        for n in [13, 26, 29] {
            all[n] = accent;
        }
        all[14] = on;
        all
    }

    /// A colour of the controls, 0xRRGGBB, as it is drawn.
    pub fn colour(&self, usual: u32) -> u32 {
        if *self == Self::WINDOWS {
            return usual;
        }
        // How much of the accent there is in each, of 255; more than all is darker.
        let much = match usual {
            0x0078d7 => 255,
            0x005499 => return if self.strong { self.accent } else { mixed(0, self.accent, 72) },
            0x7ab0dc | 0x99d1ff => 130,
            0xa8cbe8 => 90,
            0xbfdcf3 | 0xcce8ff => 64,
            0xcce4f7 => 51,
            0xd3e7f7 => 44,
            0xe3f0fa => 28,
            _ if self.strong => {
                let [red, green, blue] = [usual >> 16 & 0xff, usual >> 8 & 0xff, usual & 0xff];
                // Grounds are light and what is on them dark: the other way round.
                return if red.max(green).max(blue) - red.min(green).min(blue) > 40 { usual } else if red + green + blue >= 3 * 0xc4 { 0 } else { 0xffffff };
            }
            _ => return usual,
        };
        mixed(self.accent, if self.strong { 0 } else { 0xffffff }, much)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_windows_has_it_nothing_changes() {
        assert_eq!(Dress::WINDOWS.system(), USUAL);
        assert!([0, 0x0078d7, 0xcce4f7, 0xf0f0f0, 0xffffff].iter().all(|&c| Dress::WINDOWS.colour(c) == c));
    }

    #[test]
    fn the_accent_is_what_is_chosen() {
        let amber = Dress { accent: 0x965200, on: 0xffffff, strong: false };
        let system = amber.system();
        assert_eq!((system[13], system[14], system[29], system[5], system[8]), (0x005296, 0xffffff, 0x005296, 0xffffff, 0));
        assert_eq!((amber.colour(0x0078d7), amber.colour(0xf0f0f0), amber.colour(0x333333)), (0x965200, 0xf0f0f0, 0x333333));
        // Black is read on what is only tinted.
        assert!([0xbfdcf3, 0xcce4f7, 0xd3e7f7, 0xe3f0fa, 0xcce8ff].iter().all(|&c| amber.colour(c) >> 8 & 0xff > 0xcf && amber.colour(c) != c));
    }

    #[test]
    fn with_high_contrast_all_of_it_is_far_apart() {
        let strong = Dress { accent: 0xffff00, on: 0, strong: true };
        let system = strong.system();
        for (over, under) in [(8, 5), (18, 15), (7, 4), (9, 2), (23, 24), (7, 30)] {
            assert_eq!((system[over], system[under]), (0xffffff, 0));
        }
        assert_eq!((system[13], system[14]), (0x00ffff, 0));
        assert_eq!([0xf0f0f0, 0xffffff, 0xe1e1e1, 0x333333, 0xadadad, 0x000000, 0x0078d7, 0xf6cd6d].map(|c| strong.colour(c)), [0, 0, 0, 0xffffff, 0xffffff, 0xffffff, 0xffff00, 0xf6cd6d]);
        // White is read on what is chosen, which is dark here.
        assert_eq!(strong.colour(0xcce4f7), 0x333300);
    }
}
