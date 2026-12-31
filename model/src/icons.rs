//! The small signs of WolfOS's applications, for the taskbar and the menu
//! (ADR-0460). They are WolfOS's own, drawn like its letters: sharp points
//! at whole scales, smoothed at others.

use crate::paint::{Painter, Pattern};
use crate::paint::shape::{POINT, clear};

/// What a sign is made of at sizes with room for it (ADR-0620), in sixteenths
/// of its side.
#[derive(Clone, Copy)]
enum Part {
    /// Strokes from each point to the next.
    Line(&'static [(i8, i8)]),
    /// A box: left, top, width, height and how round.
    Edge(i8, i8, i8, i8, i8),
    /// A filled one.
    Fill(i8, i8, i8, i8, i8),
    /// The same, filled lightly.
    Tint(i8, i8, i8, i8, i8),
    /// What follows is in the colour that stands out.
    Bright,
}

use Part::{Bright, Edge, Fill, Line, Tint};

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
    /// Kinds of files, for WolfFiles, and settings (ADR-0620).
    Folder,
    Text,
    Picture,
    Music,
    Archive,
    Store,
    Search,
    Screen,
    Keyboard,
    Person,
    Shield,
    Colours,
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
            Self::Folder => Self::Files.rows(),
            Self::Text => &[0b01111100, 0b01000110, 0b01000111, 0b01011101, 0b01000001, 0b01011101, 0b01000001, 0b01111111],
            Self::Picture => &[0b11111111, 0b10000001, 0b10110001, 0b10110101, 0b10001111, 0b10111111, 0b11111111, 0b11111110],
            Self::Music => &[0b00011111, 0b00010001, 0b00011111, 0b00010001, 0b00010001, 0b01110111, 0b11111111, 0b01100110],
            Self::Archive => &[0b11111111, 0b10000001, 0b11111111, 0b01000010, 0b01011010, 0b01000010, 0b01000010, 0b01111110],
            Self::Store => &[0b00111100, 0b00100100, 0b11111111, 0b10000001, 0b10100101, 0b10011001, 0b10000001, 0b11111111],
            Self::Search => &[0b00111000, 0b01000100, 0b10000010, 0b10000010, 0b01000100, 0b00111100, 0b00000110, 0b00000011],
            Self::Screen => &[0b11111111, 0b10000001, 0b10000001, 0b10000001, 0b11111111, 0b00011000, 0b00011000, 0b01111110],
            Self::Keyboard => &[0b00000001, 0b11111111, 0b10101011, 0b11010101, 0b10101011, 0b10000001, 0b10111101, 0b11111111],
            Self::Person => &[0b00011000, 0b00111100, 0b00111100, 0b00011000, 0b01111110, 0b11111111, 0b11111111, 0b10000001],
            Self::Shield => &[0b11111111, 0b10011001, 0b10011001, 0b10011001, 0b10011001, 0b01011010, 0b00100100, 0b00011000],
            Self::Colours => &[0b00111100, 0b01001110, 0b10001111, 0b10001111, 0b10001111, 0b10001111, 0b01001110, 0b00111100],
            Self::Wolf => &[0b10000001, 0b11000011, 0b11111111, 0b10111101, 0b11111111, 0b01111110, 0b00111100, 0b00011000],
        }
    }

    const fn parts(self) -> &'static [Part] {
        match self {
            Self::Terminal => &[Tint(1, 2, 14, 12, 3), Edge(1, 2, 14, 12, 3), Bright, Line(&[(4, 6), (7, 8), (4, 10)]), Line(&[(8, 11), (12, 11)])],
            Self::Monitor => &[Line(&[(2, 2), (2, 14), (14, 14)]), Bright, Line(&[(4, 11), (6, 7), (9, 9), (13, 3)])],
            Self::Settings => &[
                Line(&[(2, 4), (14, 4)]), Line(&[(2, 8), (14, 8)]), Line(&[(2, 12), (14, 12)]),
                Bright, Fill(3, 2, 4, 4, 2), Fill(9, 6, 4, 4, 2), Fill(5, 10, 4, 4, 2),
            ],
            Self::Files | Self::Folder => &[
                Tint(1, 5, 14, 9, 2), Line(&[(1, 12), (1, 4), (2, 3), (6, 3), (8, 5), (14, 5), (15, 6), (15, 13), (14, 14), (2, 14), (1, 13), (1, 12)]),
                Bright, Line(&[(4, 11), (9, 11)]),
            ],
            Self::Editor => &[Line(&[(9, 2), (3, 2), (2, 3), (2, 13), (3, 14), (13, 14), (14, 13), (14, 8)]), Bright, Line(&[(6, 10), (7, 7), (13, 1), (15, 3), (9, 9), (6, 10)])],
            Self::Program => &[Tint(2, 2, 12, 12, 3), Edge(2, 2, 12, 12, 3), Bright, Line(&[(2, 6), (14, 6)]), Fill(4, 3, 2, 2, 1)],
            Self::Restart => &[Line(&[(13, 5), (11, 3), (8, 2), (5, 3), (3, 5), (2, 8), (3, 11), (5, 13), (8, 14), (11, 13), (13, 11), (14, 9)]), Bright, Line(&[(14, 1), (14, 5), (10, 5)])],
            Self::Power => &[Line(&[(5, 3), (3, 5), (2, 8), (3, 11), (5, 13), (8, 14), (11, 13), (13, 11), (14, 8), (13, 5), (11, 3)]), Bright, Line(&[(8, 1), (8, 7)])],
            Self::Leave => &[Line(&[(8, 2), (3, 2), (2, 3), (2, 13), (3, 14), (8, 14)]), Bright, Line(&[(6, 8), (14, 8)]), Line(&[(11, 5), (14, 8), (11, 11)])],
            Self::Bell => &[Line(&[(8, 1), (5, 3), (4, 6), (4, 9), (2, 12), (14, 12), (12, 9), (12, 6), (11, 3), (8, 1)]), Bright, Line(&[(7, 14), (9, 14)])],
            Self::Network => &[Line(&[(1, 6), (4, 4), (8, 3), (12, 4), (15, 6)]), Line(&[(4, 9), (6, 8), (8, 7), (10, 8), (12, 9)]), Bright, Fill(6, 11, 4, 4, 2)],
            Self::Offline => &[Line(&[(1, 6), (4, 4), (8, 3), (12, 4), (15, 6)]), Line(&[(4, 9), (6, 8), (8, 7), (10, 8), (12, 9)]), Line(&[(3, 14), (13, 2)])],
            Self::Sound => &[Line(&[(8, 3), (5, 6), (2, 6), (2, 10), (5, 10), (8, 13), (8, 3)]), Bright, Line(&[(11, 6), (12, 8), (11, 10)]), Line(&[(13, 3), (15, 8), (13, 13)])],
            Self::Silent => &[Line(&[(8, 3), (5, 6), (2, 6), (2, 10), (5, 10), (8, 13), (8, 3)]), Line(&[(11, 6), (15, 10)]), Line(&[(15, 6), (11, 10)])],
            Self::Text => &[Tint(3, 1, 10, 14, 2), Line(&[(9, 1), (4, 1), (3, 2), (3, 14), (4, 15), (12, 15), (13, 14), (13, 5), (9, 1), (9, 5), (13, 5)]), Bright, Line(&[(6, 9), (10, 9)]), Line(&[(6, 12), (9, 12)])],
            Self::Picture => &[Tint(1, 2, 14, 12, 2), Edge(1, 2, 14, 12, 2), Line(&[(2, 12), (6, 8), (9, 11), (11, 9), (14, 12)]), Bright, Fill(9, 4, 3, 3, 2)],
            Self::Music => &[Line(&[(6, 12), (6, 3), (13, 2), (13, 11)]), Bright, Fill(2, 10, 4, 4, 2), Fill(9, 9, 4, 4, 2)],
            Self::Archive => &[Tint(2, 6, 12, 8, 1), Edge(1, 2, 14, 4, 1), Line(&[(2, 6), (2, 13), (3, 14), (13, 14), (14, 13), (14, 6)]), Bright, Line(&[(6, 9), (10, 9)])],
            Self::Store => &[Tint(2, 5, 12, 10, 2), Edge(2, 5, 12, 10, 2), Line(&[(5, 7), (5, 3), (7, 1), (9, 1), (11, 3), (11, 7)]), Bright, Line(&[(8, 8), (8, 12)]), Line(&[(6, 10), (8, 12), (10, 10)])],
            Self::Search => &[Edge(2, 2, 9, 9, 5), Bright, Line(&[(10, 10), (14, 14)])],
            Self::Screen => &[Tint(1, 2, 14, 9, 2), Edge(1, 2, 14, 9, 2), Bright, Line(&[(5, 14), (11, 14)]), Line(&[(8, 11), (8, 14)])],
            Self::Keyboard => &[Edge(1, 4, 14, 9, 2), Line(&[(4, 7), (4, 7)]), Line(&[(7, 7), (7, 7)]), Line(&[(10, 7), (10, 7)]), Line(&[(12, 7), (12, 7)]), Bright, Line(&[(5, 10), (11, 10)])],
            Self::Person => &[Edge(5, 1, 6, 6, 3), Bright, Line(&[(2, 14), (3, 11), (5, 10), (11, 10), (13, 11), (14, 14)])],
            Self::Shield => &[Line(&[(8, 1), (2, 3), (2, 8), (4, 12), (8, 15), (12, 12), (14, 8), (14, 3), (8, 1)]), Bright, Line(&[(5, 8), (7, 10), (11, 5)])],
            Self::Colours => &[Edge(1, 1, 14, 14, 7), Bright, Fill(4, 4, 3, 3, 2), Fill(9, 4, 3, 3, 2), Fill(6, 9, 3, 3, 2)],
            // Two ears, the cheeks and the muzzle, and the eyes.
            Self::Wolf => &[
                Line(&[(2, 1), (5, 5), (8, 4), (11, 5), (14, 1), (14, 8), (11, 11), (8, 15), (5, 11), (2, 8), (2, 1)]),
                Bright, Line(&[(5, 8), (6, 9)]), Line(&[(11, 8), (10, 9)]),
            ],
        }
    }

    /// Draw it `side` units large, its lines in `colour` and what matters in
    /// it in `bright` (ADR-0620).
    pub fn draw(self, painter: &mut Painter<'_, '_>, (x, y): (i32, i32), side: u32, (colour, bright): (u32, u32)) {
        let mut own = colour;
        // As thick as letters of that size are.
        let thick = (side * POINT as u32 * 3 / 32).max(17);
        // Sixteenths of its side are as many sixteenths of a unit.
        let at = |v: i8| i32::from(v) * side as i32;
        let place = |(px, py): (i8, i8)| (x * POINT + at(px), y * POINT + at(py));
        for part in self.parts() {
            match *part {
                Bright => own = bright,
                Line(points) => {
                    for ends in points.windows(2) {
                        painter.stroke(place(ends[0]), place(ends[1]), thick, own);
                    }
                }
                Edge(l, t, w, h, r) => painter.boxed((place((l, t)), (at(w), at(h))), at(r), Some(thick), own),
                Fill(l, t, w, h, r) => painter.boxed((place((l, t)), (at(w), at(h))), at(r), None, own),
                Tint(l, t, w, h, r) => painter.boxed((place((l, t)), (at(w), at(h))), at(r), None, clear(own, 40)),
            }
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
        let icons = [Icon::Terminal, Icon::Monitor, Icon::Settings, Icon::Files, Icon::Editor, Icon::Program, Icon::Restart, Icon::Power, Icon::Leave, Icon::Wolf, Icon::Bell, Icon::Network, Icon::Offline, Icon::Sound, Icon::Silent, Icon::Text, Icon::Picture, Icon::Music, Icon::Archive, Icon::Store, Icon::Search, Icon::Screen, Icon::Keyboard, Icon::Person, Icon::Shield, Icon::Colours];
        for (n, icon) in icons.iter().enumerate() {
            assert!(icons[n + 1..].iter().all(|other| other.rows() != icon.rows()));
            assert!(icon.rows().iter().all(|&row| row != 0 && row < 256));
            // Its lines stay inside, with room for how thick they are.
            let inside = |v: i8| (1..=15).contains(&v);
            assert!(icon.parts().iter().all(|part| match *part {
                Bright => true,
                Line(points) => points.len() > 1 && points.iter().all(|&(x, y)| inside(x) && inside(y)),
                Edge(l, t, w, h, r) | Fill(l, t, w, h, r) | Tint(l, t, w, h, r) => [l, t, l + w, t + h].into_iter().all(inside) && 2 * r <= w.min(h) + 1,
            }), "{icon:?}");
            assert_eq!(icon.parts().iter().filter(|part| matches!(part, Bright)).count(), usize::from(!matches!(icon, Icon::Offline | Icon::Silent)));
        }
    }
}
