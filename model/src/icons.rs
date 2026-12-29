//! The small signs of WolfOS's applications, for the taskbar and the menu
//! (ADR-0460). They are WolfOS's own, drawn like its letters: sharp points
//! at whole scales, smoothed at others.

use crate::paint::{Painter, Pattern};

/// The sign of an application or a menu entry, 8 points on a side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Terminal,
    Monitor,
    Settings,
    Files,
    Editor,
    /// Any program with a window.
    Program,
    Restart,
    Power,
    /// An arrow out of a door.
    Leave,
    /// The head of a wolf.
    Wolf,
    /// Notices, the network and none, sound and none, for the status bar
    /// (ADR-0499).
    Bell,
    Network,
    Offline,
    Sound,
    Silent,
}

impl Icon {
    /// Points on a side.
    pub const SIDE: u32 = 8;

    const fn rows(self) -> &'static [u16; Icon::SIDE as usize] {
        match self {
            Self::Terminal => &[0b11111111, 0b10000001, 0b10100001, 0b10010001, 0b10100001, 0b10001101, 0b10000001, 0b11111111],
            Self::Monitor => &[0b00000001, 0b00000001, 0b00000101, 0b00000101, 0b00010101, 0b01010101, 0b01010101, 0b11111111],
            Self::Settings => &[0b00100000, 0b11111111, 0b00100000, 0b00000100, 0b11111111, 0b00000100, 0b00100000, 0b11111111],
            Self::Files => &[0b01110000, 0b11111111, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b11111111],
            Self::Editor => &[0b00000110, 0b00001111, 0b00011110, 0b00111100, 0b01111000, 0b01110000, 0b01000000, 0b11111111],
            Self::Program => &[0b11111111, 0b11111111, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b11111111],
            Self::Restart => &[0b00111101, 0b01000011, 0b10000111, 0b10000000, 0b10000001, 0b10000001, 0b01000010, 0b00111100],
            Self::Power => &[0b00011000, 0b01011010, 0b10011001, 0b10011001, 0b10000001, 0b10000001, 0b01000010, 0b00111100],
            Self::Leave => &[0b11110000, 0b10000100, 0b10000010, 0b10111111, 0b10111111, 0b10000010, 0b10000100, 0b11110000],
            Self::Bell => &[0b00011000, 0b00111100, 0b01111110, 0b01111110, 0b01111110, 0b11111111, 0b00011000, 0b00011000],
            Self::Network => &[0b00111100, 0b00100100, 0b00111100, 0b00011000, 0b01111110, 0b01000010, 0b11100111, 0b11100111],
            Self::Offline => &[0b10111101, 0b01100100, 0b00111100, 0b00011000, 0b01111110, 0b01000110, 0b11100111, 0b11100101],
            Self::Sound => &[0b00001000, 0b00011010, 0b01111001, 0b01111101, 0b01111101, 0b01111001, 0b00011010, 0b00001000],
            Self::Silent => &[0b00001000, 0b00011000, 0b01111101, 0b01111010, 0b01111010, 0b01111101, 0b00011000, 0b00001000],
            Self::Wolf => &[0b10000001, 0b11000011, 0b11111111, 0b10111101, 0b11111111, 0b01111110, 0b00111100, 0b00011000],
        }
    }

    /// Draw it with its corner at (`x`, `y`) of the painter's window.
    pub fn paint(self, painter: &mut Painter<'_, '_>, x: i32, y: i32, colour: u32) {
        const SIDE: u8 = Icon::SIDE as u8;
        painter.pattern(x, y, Self::SIDE, Self::SIDE, Pattern { rows: self.rows(), cols: SIDE, pitch: (SIDE, SIDE) }, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_differ_and_are_as_wide_as_they_say() {
        let icons = [Icon::Terminal, Icon::Monitor, Icon::Settings, Icon::Files, Icon::Editor, Icon::Program, Icon::Restart, Icon::Power, Icon::Leave, Icon::Wolf, Icon::Bell, Icon::Network, Icon::Offline, Icon::Sound, Icon::Silent];
        for (n, icon) in icons.iter().enumerate() {
            assert!(icons[n + 1..].iter().all(|other| other.rows() != icon.rows()));
            assert!(icon.rows().iter().all(|&row| row != 0 && row < 256));
        }
    }
}
