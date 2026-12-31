//! WolfTerminal renderer (P5): draws a `terminal::Terminal` grid into a
//! 32-bit pixel buffer, such as a compositor window, one character cell at
//! a time, redrawing only the rows that changed and the rows the cursor
//! left or entered.
//!
//! The font is WolfOS's own 5x9 bitmap set for printable ASCII (rows 0-6
//! for capitals and x-height, rows 7-8 for descenders), drawn in a 6x10
//! cell. Unicode glyph selection extends this with native Greek, Cyrillic
//! and selected symbols, leaving unsupported scalars intact in the grid. Bold uses the bright colour, inverse swaps colours, underline
//! fills the cell's last row, and the cursor is an inverted block.

#[cfg(test)]
#[path = "terminal.rs"]
pub mod terminal;
#[cfg(not(test))]
use crate::terminal;

#[cfg(any(test, wolfos_desktop))]
use wolfos_model::theme::Theme;
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::habits::Shade;
use terminal::{BOLD, Cell, INVERSE, Rows, Terminal, UNDERLINE};

pub const GLYPH_COLS: usize = 5;
pub const GLYPH_ROWS: usize = 9;
pub const CELL_W: usize = 6;
pub const CELL_H: usize = 10;

/// The 16 terminal colours, opaque 0xAARRGGBB.
pub const PALETTE: [u32; 16] = [
    0xff00_0000,
    0xffaa_0000,
    0xff00_aa00,
    0xffaa_5500,
    0xff00_00aa,
    0xffaa_00aa,
    0xff00_aaaa,
    0xffaa_aaaa,
    0xff55_5555,
    0xffff_5555,
    0xff55_ff55,
    0xffff_ff55,
    0xff55_55ff,
    0xffff_55ff,
    0xff55_ffff,
    0xffff_ffff,
];

/// The same in the desktop's dark theme: as bright as each other, and none
/// too dark to be read on it.
#[cfg(any(test, wolfos_desktop))]
pub const NIGHT: [u32; 16] = [
    0xff00_0000,
    0xffe5_736b,
    0xff6c_c084,
    0xffe0_a851,
    0xff6f_a0f2,
    0xffc0_90e6,
    0xff5c_c2cd,
    0xffd2_d9e5,
    0xff8d_98ab,
    0xffff_8f87,
    0xff8b_e39e,
    0xffff_ca72,
    0xff93_bbff,
    0xffdc_b3ff,
    0xff86_e1ea,
    0xfff7_f9fc,
];

/// The same on a light ground (ADR-0496): what is black there is the paper
/// here, and what is white the ink.
#[cfg(any(test, wolfos_desktop))]
pub const LIGHT: [u32; 16] = [
    0xfffa_fbfc,
    0xffb3_261e,
    0xff1b_7a2f,
    0xff8a_5a00,
    0xff1f_4fc4,
    0xff93_29a8,
    0xff0b_6c7e,
    0xff2a_2f38,
    0xff5f_6673,
    0xffc4_2b22,
    0xff17_7a33,
    0xff85_5b00,
    0xff2d_5be3,
    0xffa3_2bb5,
    0xff00_707f,
    0xff00_0000,
];

#[cfg(any(test, wolfos_desktop))]
pub const fn palette(theme: Theme) -> &'static [u32; 16] {
    match theme {
        Theme::Light => &LIGHT,
        Theme::Dark => &NIGHT,
        Theme::Strong => &PALETTE,
    }
}

/// One colour's lights on a ground, for whoever likes their terminal so.
#[cfg(any(test, wolfos_desktop))]
const fn one_colour(ground: u32, soft: u32, plain: u32, strong: u32) -> [u32; 16] {
    let mut all = [plain; 16];
    all[0] = ground;
    all[8] = soft;
    let mut n = 9;
    while n < 16 {
        all[n] = strong;
        n += 1;
    }
    all
}

#[cfg(any(test, wolfos_desktop))]
static AMBER: [u32; 16] = one_colour(0xff17_1005, 0xffa8_7a35, 0xfff0_ac4a, 0xffff_d596);
#[cfg(any(test, wolfos_desktop))]
static GREEN: [u32; 16] = one_colour(0xff06_140c, 0xff4f_9266, 0xff6f_d892, 0xffb9_f7cd);

/// The colours of WolfTerminal, as chosen (ADR-0627). High contrast has its
/// own whatever was chosen.
#[cfg(any(test, wolfos_desktop))]
pub fn shades(theme: Theme, shade: Shade) -> &'static [u32; 16] {
    match shade {
        _ if theme == Theme::Strong => palette(theme),
        Shade::Own => palette(theme),
        Shade::Black => &NIGHT,
        Shade::Paper => &LIGHT,
        Shade::Amber => &AMBER,
        Shade::Green => &GREEN,
    }
}

/// Five high-order bits per row, `0x10` the leftmost pixel, for 0x20..0x7e.
pub const GLYPHS: [[u8; GLYPH_ROWS]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04, 0x00, 0x00], // '!'
    [0x0a, 0x0a, 0x0a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x0a, 0x0a, 0x1f, 0x0a, 0x1f, 0x0a, 0x0a, 0x00, 0x00], // '#'
    [0x04, 0x0f, 0x14, 0x0e, 0x05, 0x1e, 0x04, 0x00, 0x00], // '$'
    [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03, 0x00, 0x00], // '%'
    [0x0c, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0d, 0x00, 0x00], // '&'
    [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // "'"
    [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02, 0x00, 0x00], // '('
    [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08, 0x00, 0x00], // ')'
    [0x00, 0x04, 0x15, 0x0e, 0x15, 0x04, 0x00, 0x00, 0x00], // '*'
    [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00, 0x00, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c, 0x04, 0x08], // ','
    [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c, 0x00, 0x00], // '.'
    [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10, 0x00, 0x00], // '/'
    [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e, 0x00, 0x00], // '0'
    [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00], // '1'
    [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f, 0x00, 0x00], // '2'
    [0x1e, 0x01, 0x01, 0x0e, 0x01, 0x01, 0x1e, 0x00, 0x00], // '3'
    [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02, 0x00, 0x00], // '4'
    [0x1f, 0x10, 0x10, 0x1e, 0x01, 0x01, 0x1e, 0x00, 0x00], // '5'
    [0x0e, 0x10, 0x10, 0x1e, 0x11, 0x11, 0x0e, 0x00, 0x00], // '6'
    [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08, 0x00, 0x00], // '7'
    [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e, 0x00, 0x00], // '8'
    [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x01, 0x0e, 0x00, 0x00], // '9'
    [0x00, 0x0c, 0x0c, 0x00, 0x0c, 0x0c, 0x00, 0x00, 0x00], // ':'
    [0x00, 0x0c, 0x0c, 0x00, 0x0c, 0x0c, 0x04, 0x08, 0x00], // ';'
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02, 0x00, 0x00], // '<'
    [0x00, 0x00, 0x1f, 0x00, 0x1f, 0x00, 0x00, 0x00, 0x00], // '='
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08, 0x00, 0x00], // '>'
    [0x0e, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04, 0x00, 0x00], // '?'
    [0x0e, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0e, 0x00, 0x00], // '@'
    [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11, 0x00, 0x00], // 'A'
    [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e, 0x00, 0x00], // 'B'
    [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e, 0x00, 0x00], // 'C'
    [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e, 0x00, 0x00], // 'D'
    [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f, 0x00, 0x00], // 'E'
    [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10, 0x00, 0x00], // 'F'
    [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f, 0x00, 0x00], // 'G'
    [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11, 0x00, 0x00], // 'H'
    [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00], // 'I'
    [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0c, 0x00, 0x00], // 'J'
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11, 0x00, 0x00], // 'K'
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f, 0x00, 0x00], // 'L'
    [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11, 0x00, 0x00], // 'M'
    [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11, 0x00, 0x00], // 'N'
    [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00], // 'O'
    [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10, 0x00, 0x00], // 'P'
    [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d, 0x00, 0x00], // 'Q'
    [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11, 0x00, 0x00], // 'R'
    [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e, 0x00, 0x00], // 'S'
    [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x00], // 'T'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00], // 'U'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04, 0x00, 0x00], // 'V'
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0a, 0x00, 0x00], // 'W'
    [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11, 0x00, 0x00], // 'X'
    [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04, 0x00, 0x00], // 'Y'
    [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f, 0x00, 0x00], // 'Z'
    [0x0e, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0e, 0x00, 0x00], // '['
    [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01, 0x00, 0x00], // '\\'
    [0x0e, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0e, 0x00, 0x00], // ']'
    [0x04, 0x0a, 0x11, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f, 0x00, 0x00], // '_'
    [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '`'
    [0x00, 0x00, 0x0e, 0x01, 0x0f, 0x11, 0x0f, 0x00, 0x00], // 'a'
    [0x10, 0x10, 0x1e, 0x11, 0x11, 0x11, 0x1e, 0x00, 0x00], // 'b'
    [0x00, 0x00, 0x0e, 0x10, 0x10, 0x11, 0x0e, 0x00, 0x00], // 'c'
    [0x01, 0x01, 0x0f, 0x11, 0x11, 0x11, 0x0f, 0x00, 0x00], // 'd'
    [0x00, 0x00, 0x0e, 0x11, 0x1f, 0x10, 0x0e, 0x00, 0x00], // 'e'
    [0x06, 0x09, 0x08, 0x1c, 0x08, 0x08, 0x08, 0x00, 0x00], // 'f'
    [0x00, 0x00, 0x0f, 0x11, 0x11, 0x11, 0x0f, 0x01, 0x0e], // 'g'
    [0x10, 0x10, 0x1e, 0x11, 0x11, 0x11, 0x11, 0x00, 0x00], // 'h'
    [0x04, 0x00, 0x0c, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00], // 'i'
    [0x02, 0x00, 0x06, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c], // 'j'
    [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12, 0x00, 0x00], // 'k'
    [0x0c, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00], // 'l'
    [0x00, 0x00, 0x1a, 0x15, 0x15, 0x15, 0x11, 0x00, 0x00], // 'm'
    [0x00, 0x00, 0x1e, 0x11, 0x11, 0x11, 0x11, 0x00, 0x00], // 'n'
    [0x00, 0x00, 0x0e, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00], // 'o'
    [0x00, 0x00, 0x1e, 0x11, 0x11, 0x11, 0x1e, 0x10, 0x10], // 'p'
    [0x00, 0x00, 0x0f, 0x11, 0x11, 0x11, 0x0f, 0x01, 0x01], // 'q'
    [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10, 0x00, 0x00], // 'r'
    [0x00, 0x00, 0x0f, 0x10, 0x0e, 0x01, 0x1e, 0x00, 0x00], // 's'
    [0x08, 0x08, 0x1c, 0x08, 0x08, 0x09, 0x06, 0x00, 0x00], // 't'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0d, 0x00, 0x00], // 'u'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0a, 0x04, 0x00, 0x00], // 'v'
    [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0a, 0x00, 0x00], // 'w'
    [0x00, 0x00, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x00, 0x00], // 'x'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0f, 0x01, 0x0e], // 'y'
    [0x00, 0x00, 0x1f, 0x02, 0x04, 0x08, 0x1f, 0x00, 0x00], // 'z'
    [0x03, 0x04, 0x04, 0x08, 0x04, 0x04, 0x03, 0x00, 0x00], // '{'
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x00], // '|'
    [0x18, 0x04, 0x04, 0x02, 0x04, 0x04, 0x18, 0x00, 0x00], // '}'
    [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00, 0x00], // '~'
];

/// Latin-5 letters beyond ASCII that have a glyph, sorted by byte.
pub const LATIN5_GLYPHS: [(u8, [u8; GLYPH_ROWS]); 24] = [
    (0xa3, [0x06, 0x09, 0x08, 0x1c, 0x08, 0x09, 0x1e, 0x00, 0x00]), // '£'
    (0xc2, [0x04, 0x0a, 0x0e, 0x11, 0x1f, 0x11, 0x11, 0x00, 0x00]), // 'Â'
    (0xc7, [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e, 0x04, 0x08]), // 'Ç'
    (0xca, [0x04, 0x0a, 0x1f, 0x10, 0x1e, 0x10, 0x1f, 0x00, 0x00]), // 'Ê'
    (0xce, [0x04, 0x0a, 0x0e, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00]), // 'Î'
    (0xd0, [0x11, 0x0e, 0x10, 0x17, 0x11, 0x11, 0x0f, 0x00, 0x00]), // 'Ğ'
    (0xd4, [0x04, 0x0a, 0x0e, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00]), // 'Ô'
    (0xd6, [0x0a, 0x0e, 0x11, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00]), // 'Ö'
    (0xdb, [0x04, 0x0a, 0x11, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00]), // 'Û'
    (0xdc, [0x0a, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00]), // 'Ü'
    (0xdd, [0x04, 0x0e, 0x04, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00]), // 'İ'
    (0xde, [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e, 0x04, 0x08]), // 'Ş'
    (0xe2, [0x04, 0x0a, 0x0e, 0x01, 0x0f, 0x11, 0x0f, 0x00, 0x00]), // 'â'
    (0xe7, [0x00, 0x00, 0x0e, 0x10, 0x10, 0x11, 0x0e, 0x04, 0x08]), // 'ç'
    (0xe9, [0x02, 0x04, 0x0e, 0x11, 0x1f, 0x10, 0x0e, 0x00, 0x00]), // 'é'
    (0xea, [0x04, 0x0a, 0x0e, 0x11, 0x1f, 0x10, 0x0e, 0x00, 0x00]), // 'ê'
    (0xee, [0x04, 0x0a, 0x0c, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00]), // 'î'
    (0xf0, [0x11, 0x0e, 0x0f, 0x11, 0x11, 0x11, 0x0f, 0x01, 0x0e]), // 'ğ'
    (0xf4, [0x04, 0x0a, 0x00, 0x0e, 0x11, 0x11, 0x0e, 0x00, 0x00]), // 'ô'
    (0xf6, [0x0a, 0x00, 0x0e, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00]), // 'ö'
    (0xfb, [0x04, 0x0a, 0x11, 0x11, 0x11, 0x13, 0x0d, 0x00, 0x00]), // 'û'
    (0xfc, [0x0a, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0d, 0x00, 0x00]), // 'ü'
    (0xfd, [0x00, 0x00, 0x0c, 0x04, 0x04, 0x04, 0x0e, 0x00, 0x00]), // 'ı'
    (0xfe, [0x00, 0x00, 0x0f, 0x10, 0x0e, 0x01, 0x1e, 0x04, 0x08]), // 'ş'
];

/// The glyph for one ISO-8859-9 byte. No-break space is a space; anything
/// else without a glyph is `?`.
pub fn glyph(ch: u8) -> &'static [u8; GLYPH_ROWS] {
    let index = match ch {
        0x20..0x7f => ch - 0x20,
        0xa0 => 0,
        _ => match LATIN5_GLYPHS.binary_search_by_key(&ch, |&(byte, _)| byte) {
            Ok(i) => return &LATIN5_GLYPHS[i].1,
            Err(_) => b'?' - 0x20,
        },
    };
    &GLYPHS[usize::from(index)]
}

/// Build a seven-row design with two blank descender rows.
const fn seven(rows: [u8; 7]) -> [u8; GLYPH_ROWS] {
    [rows[0], rows[1], rows[2], rows[3], rows[4], rows[5], rows[6], 0, 0]
}

/// What shows for a character no font has: an empty box, which no character
/// a person types looks like.
pub const MISSING: [u8; GLYPH_ROWS] = seven([31, 17, 17, 17, 17, 17, 31]);
/// U+FFFD, which stands for text that is not text: a crossed box.
pub const BROKEN: [u8; GLYPH_ROWS] = seven([31, 17, 27, 21, 27, 17, 31]);

/// A compact, original WolfOS bitmap extension. Identical letter shapes
/// reuse the existing ASCII design rather than changing the scalar stored
/// by the terminal. A character without a design here shows as
/// [`MISSING`], one that could not be decoded as [`BROKEN`].
pub fn unicode_glyph(ch: char) -> [u8; GLYPH_ROWS] {
    if let Some(byte) = terminal::latin5(ch as u32) {
        let rows = glyph(byte);
        // Some Latin-5 characters do not yet have a bitmap.
        if byte == b'?' || rows != glyph(b'?') {
            return *rows;
        }
    }

    // Precomposed accents; the original Latin-5 bitmaps above take precedence.
    // Every base here is an unaccented character, so recursion is one level.
    let accent = match ch {
        'Ά' => Some(('Α', [2, 4])), 'Έ' => Some(('Ε', [2, 4])),
        'Ή' => Some(('Η', [2, 4])), 'Ί' => Some(('Ι', [2, 4])),
        'Ό' => Some(('Ο', [2, 4])), 'Ύ' => Some(('Υ', [2, 4])),
        'Ώ' => Some(('Ω', [2, 4])),
        'ά' => Some(('α', [2, 4])), 'έ' => Some(('ε', [2, 4])),
        'ή' => Some(('η', [2, 4])), 'ί' => Some(('ι', [2, 4])),
        'ό' => Some(('ο', [2, 4])), 'ύ' => Some(('υ', [2, 4])),
        'ώ' => Some(('ω', [2, 4])),
        'Ϊ' => Some(('Ι', [10, 0])), 'Ϋ' => Some(('Υ', [10, 0])),
        'ϊ' => Some(('ι', [10, 0])), 'ϋ' => Some(('υ', [10, 0])),
        'ΐ' => Some(('ι', [4, 10])), 'ΰ' => Some(('υ', [4, 10])),
        'À' => Some(('A', [8, 4])), 'Á' => Some(('A', [2, 4])),
        'Ä' => Some(('A', [10, 0])), 'Ã' => Some(('A', [13, 22])),
        'Å' => Some(('A', [4, 10])),
        'È' => Some(('E', [8, 4])), 'É' => Some(('E', [2, 4])),
        'Ë' => Some(('E', [10, 0])),
        'Ì' => Some(('I', [8, 4])), 'Í' => Some(('I', [2, 4])),
        'Ï' => Some(('I', [10, 0])),
        'Ñ' => Some(('N', [13, 22])),
        'Ò' => Some(('O', [8, 4])), 'Ó' => Some(('O', [2, 4])),
        'Õ' => Some(('O', [13, 22])),
        'Ù' => Some(('U', [8, 4])), 'Ú' => Some(('U', [2, 4])),
        'Ý' => Some(('Y', [2, 4])), 'Ÿ' => Some(('Y', [10, 0])),
        'à' => Some(('a', [8, 4])), 'á' => Some(('a', [2, 4])),
        'ä' => Some(('a', [10, 0])), 'ã' => Some(('a', [13, 22])),
        'å' => Some(('a', [4, 10])),
        'è' => Some(('e', [8, 4])), 'ë' => Some(('e', [10, 0])),
        'ì' => Some(('ı', [8, 4])), 'í' => Some(('ı', [2, 4])),
        'ï' => Some(('ı', [10, 0])),
        'ñ' => Some(('n', [13, 22])),
        'ò' => Some(('o', [8, 4])), 'ó' => Some(('o', [2, 4])),
        'õ' => Some(('o', [13, 22])),
        'ù' => Some(('u', [8, 4])), 'ú' => Some(('u', [2, 4])),
        'ý' => Some(('y', [2, 4])), 'ÿ' => Some(('y', [10, 0])),
        _ => None,
    };
    if let Some((base, mark)) = accent {
        let mut rows = unicode_glyph(base);
        if rows[0] != 0 || rows[1] != 0 {
            // Capitals use the full height; move their seven body rows
            // down, retaining the existing fixed-width cell geometry.
            rows.copy_within(..7, 2);
        }
        rows[..2].copy_from_slice(&mark);
        return rows;
    }

    // Unaccented, visually equivalent shapes.
    let alias = match ch {
        'Α' | 'А' => b'A', 'Β' | 'В' => b'B', 'Ε' | 'Е' => b'E',
        'Ζ' => b'Z', 'Η' | 'Н' => b'H', 'Ι' | 'І' => b'I',
        'Κ' | 'К' => b'K', 'Μ' | 'М' => b'M', 'Ν' => b'N',
        'Ο' | 'О' => b'O', 'Ρ' | 'Р' => b'P', 'Τ' | 'Т' => b'T',
        'Υ' => b'Y', 'Χ' | 'Х' => b'X', 'С' => b'C',
        'а' => b'a', 'е' => b'e', 'о' | 'ο' => b'o',
        'р' | 'ρ' => b'p', 'с' => b'c', 'у' => b'y', 'х' | 'χ' => b'x',
        'і' => b'i', 'Ѕ' => b'S', 'ѕ' => b's', 'Ј' => b'J', 'ј' => b'j',
        _ => 0,
    };
    if alias != 0 {
        return *glyph(alias);
    }

    seven(match ch {
        // Greek: basic alphabet and final sigma. Lowercase eta, rho,
        // gamma, mu and others extend below the baseline where needed.
        // Latin-1 signs a German keyboard types.
        '§' => [14,16,14,17,14,1,14],
        '´' => [2,4,0,0,0,0,0],
        '²' => [12,2,4,8,14,0,0],
        '³' => [12,2,12,2,12,0,0],
        'Γ' => [31,16,16,16,16,16,16],
        'Δ' => [4,10,10,17,17,17,31],
        'Θ' => [14,17,17,31,17,17,14],
        'Λ' => [4,10,10,17,17,17,17],
        'Ξ' => [31,0,0,14,0,0,31],
        'Π' => [31,17,17,17,17,17,17],
        'Σ' => [31,16,8,4,8,16,31],
        'Φ' => [4,14,21,21,21,14,4],
        'Ψ' => [21,21,21,14,4,4,4],
        'Ω' => [14,17,17,17,10,10,27],
        'α' => [0,0,0,13,18,18,13],
        'β' => return [12,18,18,28,18,18,28,16,16],
        'γ' => return [0,0,0,17,17,10,4,4,4],
        'δ' => [15,8,4,14,17,17,14],
        'ε' => [0,0,0,14,16,28,15],
        'ζ' => return [31,2,4,8,16,16,14,2,12],
        'η' => return [0,0,0,30,17,17,17,1,1],
        'θ' => [14,17,17,31,17,17,14],
        'ι' => [0,0,0,4,4,4,6],
        'κ' => [0,0,0,18,20,24,20],
        'λ' => [8,8,4,4,10,10,17],
        // The micro sign (German AltGr+M) is drawn as mu.
        'μ' | 'µ' => return [0,0,0,17,17,17,30,16,16],
        'ν' => [0,0,0,17,17,10,4],
        'ξ' => return [14,8,4,14,16,16,14,2,12],
        'π' => [0,0,0,31,10,10,10],
        'σ' => [0,0,0,15,18,18,12],
        'ς' => return [0,0,0,14,16,16,14,2,12],
        'τ' => [0,0,0,31,4,4,3],
        'υ' => [0,0,0,17,17,17,14],
        'φ' => return [4,4,4,14,21,21,14,4,4],
        'ψ' => return [0,0,0,21,21,21,14,4,4],
        'ω' => [0,0,0,21,21,21,10],
        // Cyrillic: Russian alphabet plus Ukrainian/Belarusian letters.
        'Б' => [31,16,16,30,17,17,30],
        'Г' => [31,16,16,16,16,16,16],
        'Д' => return [6,10,10,10,10,31,17,17,0],
        'Ё' => [10,31,16,30,16,16,31],
        'Ж' => [21,21,14,4,14,21,21],
        'З' => [14,17,1,6,1,17,14],
        'И' => [17,17,19,21,25,17,17],
        'Й' => [10,4,17,19,21,25,17],
        'Л' => [7,9,9,9,9,9,17],
        'П' => [31,17,17,17,17,17,17],
        'У' => [17,17,10,4,4,8,16],
        'Ф' => [4,14,21,21,21,14,4],
        'Ц' => return [18,18,18,18,18,18,31,1,1],
        'Ч' => [17,17,17,15,1,1,1],
        'Ш' => [21,21,21,21,21,21,31],
        'Щ' => return [21,21,21,21,21,21,31,1,1],
        'Ъ' => [24,8,8,14,9,9,14],
        'Ы' => [17,17,17,29,21,21,29],
        'Ь' => [16,16,16,30,17,17,30],
        'Э' => [14,17,1,7,1,17,14],
        'Ю' => [18,21,21,29,21,21,18],
        'Я' => [15,17,17,15,5,9,17],
        'б' => [3,12,16,30,17,17,14],
        'в' => [0,0,0,30,17,30,31],
        'г' => [0,0,0,31,16,16,16],
        'д' => return [0,0,0,6,10,10,31,17,17],
        'ё' => [10,0,14,17,31,16,14],
        'ж' => [0,0,0,21,14,4,21],
        'з' => [0,0,14,1,6,1,14],
        'и' => [0,0,0,17,19,21,25],
        'й' => [10,4,0,17,19,21,25],
        'к' => [0,0,0,18,20,24,20],
        'л' => [0,0,0,7,9,9,17],
        'м' => [0,0,0,17,27,21,17],
        'н' => [0,0,0,17,31,17,17],
        'п' => [0,0,0,31,17,17,17],
        'т' => [0,0,0,31,4,4,4],
        'ф' => return [4,4,14,21,21,14,4,4,0],
        'ц' => return [0,0,0,18,18,18,31,1,1],
        'ч' => [0,0,0,17,17,15,1],
        'ш' => [0,0,0,21,21,21,31],
        'щ' => return [0,0,0,21,21,21,31,1,1],
        'ъ' => [0,0,0,24,14,9,14],
        'ы' => [0,0,0,17,29,21,29],
        'ь' => [0,0,0,16,30,17,30],
        'э' => [0,0,0,14,1,7,14],
        'ю' => [0,0,0,18,21,29,18],
        'я' => [0,0,0,15,17,15,9],
        'Є' => [14,17,16,30,16,17,14],
        'є' => [0,0,0,14,16,28,14],
        'Ї' => [10,14,4,4,4,4,14],
        'ї' => [10,0,12,4,4,4,14],
        'Ґ' => [3,31,16,16,16,16,16],
        'ґ' => [0,0,3,31,16,16,16],
        'Ў' => [10,4,17,10,4,8,16],
        'ў' => return [10,4,0,17,17,10,4,8,16],
        // Selected symbols for ordinary diagnostics and terminal UIs.
        'Æ' => [15,20,20,30,20,20,23],
        'æ' => [0,0,0,15,5,31,23],
        'Œ' => [15,20,20,23,20,20,15],
        'œ' => [0,0,0,15,21,23,15],
        'Ø' => [15,17,19,21,25,17,30],
        'ø' => [0,0,0,15,21,19,30],
        'Ð' => [14,9,9,29,9,9,14],
        'ð' => [10,4,10,14,17,17,14],
        'Þ' => [16,16,30,17,17,30,16],
        'þ' => return [16,16,16,30,17,17,30,16,16],
        'ß' => return [12,18,18,20,18,18,28,16,0],
        '€' => [7,8,30,8,30,8,7],
        '₺' => [8,8,14,24,10,10,12],
        '°' => [6,9,9,6,0,0,0],
        '±' => [0,4,31,4,0,31,0],
        '×' => [0,17,10,4,10,17,0],
        '÷' => [0,4,0,31,0,4,0],
        '←' => [0,4,8,31,8,4,0],
        '→' => [0,4,2,31,2,4,0],
        '↑' => [4,14,21,4,4,4,0],
        '↓' => [4,4,4,21,14,4,0],
        '✓' => [0,0,1,2,20,8,0],
        '…' => [0,0,0,0,0,0,21],
        '\u{fffd}' => return BROKEN,
        _ => return MISSING,
    })
}

#[cfg(not(wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The buffer is smaller than its geometry, or the pitch is short.
    InvalidTarget,
    /// The grid doesn't fit the target.
    TooSmall,
}

#[cfg(not(wolfos_desktop))]
pub struct Target<'a> {
    pub width: usize,
    pub height: usize,
    /// Pixels per row.
    pub pitch: usize,
    pub pixels: &'a mut [u32],
}

#[cfg(not(wolfos_desktop))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub rows: Rows,
    pub cells: u32,
}

/// Remembers where the cursor was drawn, so moving it redraws both rows.
#[derive(Default)]
pub struct Renderer {
    drawn_cursor: Option<(usize, usize)>,
}

impl Renderer {
    /// Nothing drawn yet; usable in a constant.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-stdvga-terminal-smoke"))]
    pub const fn new() -> Self {
        Self { drawn_cursor: None }
    }

    /// Draw every row that changed since the last frame.
    #[cfg(not(wolfos_desktop))]
    pub fn frame<const COLS: usize, const ROWS: usize, const NAMES: usize>(
        &mut self,
        term: &mut Terminal<COLS, ROWS, NAMES>,
        target: &mut Target<'_>,
    ) -> Result<Frame, Error> {
        let (cols, rows_used) = term.size();
        check(cols, rows_used, target)?;
        let rows = self.changes(term);
        let cursor = self.drawn_cursor;
        let mut frame = Frame { rows, cells: 0 };
        for row in (0..rows_used).filter(|&row| rows.has(row)) {
            for col in 0..cols {
                let inverted = cursor == Some((row, col));
                draw_cell(target, row, col, term.cell(row, col), inverted);
                frame.cells += 1;
            }
        }
        Ok(frame)
    }

    /// Where the cursor was when the rows were last asked for.
    #[cfg(any(test, wolfos_desktop))]
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.drawn_cursor
    }

    /// The rows that look different since the last call; they count as
    /// drawn from now on.
    pub fn changes<const COLS: usize, const ROWS: usize, const NAMES: usize>(&mut self, term: &mut Terminal<COLS, ROWS, NAMES>) -> Rows {
        let cursor = term.cursor_visible().then(|| term.cursor());
        let mut rows = term.take_dirty();
        if self.drawn_cursor != cursor {
            for (row, _) in [self.drawn_cursor, cursor].into_iter().flatten() {
                rows.add(row);
            }
        }
        self.drawn_cursor = cursor;
        rows
    }
}

#[cfg(not(wolfos_desktop))]
fn check(cols: usize, rows: usize, target: &Target<'_>) -> Result<(), Error> {
    let needed = target
        .pitch
        .checked_mul(target.height)
        .ok_or(Error::InvalidTarget)?;
    if target.pitch < target.width || target.pixels.len() < needed {
        return Err(Error::InvalidTarget);
    }
    if cols * CELL_W > target.width || rows * CELL_H > target.height {
        return Err(Error::TooSmall);
    }
    Ok(())
}

/// Foreground and background for a cell.
#[cfg(any(test, not(wolfos_desktop)))]
pub fn colours(cell: Cell, cursor: bool) -> (u32, u32) {
    colours_on(cell, cursor, PALETTE[0], &PALETTE)
}

/// The same where the first background colour shows as `ground`.
fn colours_on(cell: Cell, cursor: bool, ground: u32, palette: &[u32; 16]) -> (u32, u32) {
    let mut fg = cell.fg();
    if cell.attrs() & BOLD != 0 && fg < 8 {
        fg += 8;
    }
    let bg = if cell.bg() == 0 { ground } else { palette[usize::from(cell.bg())] };
    let (mut fg, mut bg) = (palette[usize::from(fg)], bg);
    if (cell.attrs() & INVERSE != 0) != cursor {
        core::mem::swap(&mut fg, &mut bg);
    }
    (fg, bg)
}

/// Draw the cells of `term` that the painter's tile shows, each
/// `CELL_W` x `CELL_H` units (ADR-0445). At 100% this is what
/// [`Renderer::frame`] draws, on `ground` where that is black. No
/// character is closer to its background than `theme` lets it (ADR-0458).
#[cfg(any(test, wolfos_desktop))]
pub fn paint<const COLS: usize, const ROWS: usize, const NAMES: usize>(
    term: &Terminal<COLS, ROWS, NAMES>,
    cursor: Option<(usize, usize)>,
    (ground, theme, palette): (u32, Theme, &[u32; 16]),
    (width, height): (u32, u32),
    painter: &mut wolfos_model::paint::Painter<'_, '_>,
) {
    let (cols, rows) = painter.cells((width, height));
    let (all_cols, all_rows) = term.size();
    let cols = cols.start..cols.end.min(all_cols);
    for row in rows.start..rows.end.min(all_rows) {
        let look = |col: usize| {
            let (fg, bg) = colours_on(term.cell(row, col), (cursor == Some((row, col))) != term.is_chosen(row, col), ground, palette);
            (wolfos_model::ease::readable(fg, bg, theme.least()), bg)
        };
        let y = (row as u32 * height) as i32;
        let mut even = painter.take_typesetter();
        // A line with anything the designs here don't have is set as a whole.
        if (0..all_cols).any(|col| needs_type(term, term.cell(row, col))) && let Some(setter) = even.take() {
            setter.begin_in((width as i32, height as i32));
            set_line(term, row, look, setter);
            setter.draw(painter, 0, y, |painter, setter, x, ch, fg| paint_letter(painter, Some(setter), (x, y), (width, height), ch, (fg, false)));
            painter.put_typesetter(setter);
            continue;
        }
        // Backgrounds first, in runs of one colour.
        let mut from = cols.start;
        while from < cols.end {
            let (_, bg) = look(from);
            let to = (from + 1..cols.end).find(|&col| look(col).1 != bg).unwrap_or(cols.end);
            painter.fill((from as u32 * width) as i32, y, (to - from) as u32 * width, height, bg);
            from = to;
        }
        for col in cols.clone() {
            let cell = term.cell(row, col);
            let (fg, _) = look(col);
            let x = (col as u32 * width) as i32;
            if cell.ch() != ' ' && cell.ch() != terminal::WIDE_TAIL {
                paint_letter(painter, even.as_deref_mut(), (x, y), (width, height), cell.ch(), (fg, cell.attrs() & BOLD != 0));
            }
            if cell.attrs() & UNDERLINE != 0 {
                painter.fill(x, y + height as i32 - 1, width, 1, fg);
            }
        }
        if let Some(setter) = even {
            painter.put_typesetter(setter);
        }
    }
}

/// Whether there is a design of a character here.
#[cfg(any(test, wolfos_desktop))]
pub fn has_glyph(ch: char) -> bool {
    unicode_glyph(ch) != MISSING
}

/// Whether a cell shows as it should only by a font and in its line.
#[cfg(any(test, wolfos_desktop))]
fn needs_type<const COLS: usize, const ROWS: usize, const NAMES: usize>(term: &Terminal<COLS, ROWS, NAMES>, cell: Cell) -> bool {
    let ch = cell.ch();
    ch > '~' && ch != terminal::WIDE_TAIL && (term.is_cluster(cell) || !has_glyph(ch))
}

/// Give the clusters of a row to `setter`, in the order they are read.
#[cfg(any(test, wolfos_desktop))]
fn set_line<const COLS: usize, const ROWS: usize, const NAMES: usize>(
    term: &Terminal<COLS, ROWS, NAMES>, row: usize, look: impl Fn(usize) -> (u32, u32), setter: &mut wolfos_model::typeset::Typesetter,
) {
    let (cols, _) = term.size();
    let mut all = ['\0'; terminal::CLUSTER];
    let mut col = 0;
    while col < cols {
        let cell = term.cell(row, col);
        let count = term.cluster(cell, &mut all);
        let cells = 1 + usize::from(col + 1 < cols && term.cell(row, col + 1).ch() == terminal::WIDE_TAIL && !term.is_cluster(term.cell(row, col + 1)));
        let (fg, bg) = look(col);
        let designed = count == 1 && (has_glyph(all[0]) || setter.has_even(all[0]));
        if !setter.push(&all[..count], cells as u8, designed, (fg, bg, cell.attrs() & UNDERLINE != 0)) {
            break;
        }
        col += cells;
    }
    setter.arrange();
}

/// Draw a letter in a cell of the window (ADR-0621): by the font whose letters
/// are all as wide, or where that has none or there is none, by its design.
#[cfg(any(test, wolfos_desktop))]
pub fn paint_letter(
    painter: &mut wolfos_model::paint::Painter<'_, '_>, setter: Option<&mut wolfos_model::typeset::Typesetter>, at: (i32, i32), cell: (u32, u32), ch: char,
    (colour, bold): (u32, bool),
) {
    if !setter.is_some_and(|setter| setter.even(painter, at, cell, ch, (colour, bold))) {
        paint_glyph(painter, at, cell, &unicode_glyph(ch), colour);
    }
}

/// Draw one glyph's strokes in the cell at (`x`, `y`) of the window.
#[cfg(any(test, wolfos_desktop))]
fn paint_glyph(painter: &mut wolfos_model::paint::Painter<'_, '_>, (x, y): (i32, i32), (width, height): (u32, u32), rows: &[u8; GLYPH_ROWS], colour: u32) {
    let rows = rows.map(u16::from);
    let pattern = wolfos_model::paint::Pattern { rows: &rows, cols: GLYPH_COLS as u8, pitch: (CELL_W as u8, CELL_H as u8) };
    painter.pattern(x, y, width, height, pattern, colour);
}

#[cfg(not(wolfos_desktop))]
fn draw_cell(target: &mut Target<'_>, row: usize, col: usize, cell: Cell, cursor: bool) {
    let (fg, bg) = colours(cell, cursor);
    // A wide character's second cell is drawn blank, in its colours.
    let rows = if cell.ch() == terminal::WIDE_TAIL { [0; GLYPH_ROWS] } else { unicode_glyph(cell.ch()) };
    let underline = cell.attrs() & UNDERLINE != 0;
    for y in 0..CELL_H {
        let line = (row * CELL_H + y) * target.pitch + col * CELL_W;
        let bits = rows.get(y).copied().unwrap_or(0);
        for x in 0..CELL_W {
            let lit = (x < GLYPH_COLS && bits & (0x10 >> x) != 0) || (underline && y == CELL_H - 1);
            target.pixels[line + x] = if lit { fg } else { bg };
        }
    }
}

/// A fixed terminal session rendered frame by frame, published here so the
/// emulator smoke and the host tests check the same image.
#[cfg(any(test, feature = "qemu-stdvga-terminal-smoke"))]
pub mod scene {
    use super::{CELL_H, CELL_W, Frame, Renderer, Target, Terminal};

    pub const COLS: usize = 40;
    pub const ROWS: usize = 12;
    pub const WIDTH: usize = COLS * CELL_W;
    pub const HEIGHT: usize = ROWS * CELL_H;
    pub const PIXELS: usize = WIDTH * HEIGHT;

    /// Each chunk is fed, then one frame is drawn.
    pub const SESSION: [&[u8]; 9] = [
        b"\x1b[1;36mWolfOS\x1b[m terminal \x1b[33mv0\x1b[m\r\n",
        b"$ ls /system\r\nboot  drivers  shield  recovery\r\n",
        b"$ echo \xc3\xa7a\xc4\x9f \xe2\x82\xac\r\n",
        b"\x1b[7m inverse \x1b[27m \x1b[4munderline\x1b[24m \x1b[1;31mbold red\x1b[m\r\n",
        b"0123456789012345678901234567890123456789wrapped line\r\n",
        b"\x1b[8;30H\x1b[35mx\x1b[m\x1b[3;1H\x1b[2Kcleared row 3",
        b"\x1b[2;3r\x1b[3;1H\n\x1b[r\x1b[9;1Hone\r\ntwo\r\nthree\r\n",
        b"\x1b[12;1H\x1b[42m$ \x1b[m\x1b[?25l",
        b"\x1b[?25h_",
    ];

    // ADR-0331: the € in row 3, column 11 (zero-based) is now an actual
    // glyph, not the old question-mark fallback. No other pixel changed.
    pub const FNV: u64 = 0x44bc_aefd_fc4d_3a35;
    pub const FRAMES: u32 = 9;
    pub const CELLS: u32 = 1280;

    pub struct Fnv(pub u64);

    impl Fnv {
        pub fn new() -> Self {
            Self(0xcbf2_9ce4_8422_2325)
        }

        pub fn pixels(&mut self, pixels: &[u32]) {
            for pixel in pixels {
                for byte in pixel.to_le_bytes() {
                    self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
    }

    /// Play the session into `pixels` (WIDTH x HEIGHT, no padding).
    pub fn render(pixels: &mut [u32]) -> Result<(u32, u32), super::Error> {
        let mut term = Terminal::<COLS, ROWS>::new();
        let mut renderer = Renderer::new();
        let mut target = Target {
            width: WIDTH,
            height: HEIGHT,
            pitch: WIDTH,
            pixels,
        };
        let (mut frames, mut cells) = (0u32, 0u32);
        for chunk in SESSION {
            term.feed(chunk);
            let Frame { cells: drawn, .. } = renderer.frame(&mut term, &mut target)?;
            frames += 1;
            cells += drawn;
        }
        Ok((frames, cells))
    }

    pub fn fnv(pixels: &[u32]) -> u64 {
        let mut fnv = Fnv::new();
        fnv.pixels(pixels);
        fnv.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At 100% a painted terminal is what the renderer draws, pixel for
    /// pixel, whatever tiles it is painted in.
    #[test]
    fn on_paper_every_colour_can_be_read() {
        use wolfos_model::ease::contrast;
        for (n, &colour) in LIGHT.iter().enumerate().skip(1) {
            assert!(contrast(colour, LIGHT[0]) >= 45, "{n}: {}", contrast(colour, LIGHT[0]));
        }
        for (n, &colour) in NIGHT.iter().enumerate().skip(1) {
            let ground = Theme::Dark.tokens().sunk;
            assert!(contrast(colour, ground) >= 45, "{n}: {}", contrast(colour, ground));
        }
        assert!(contrast(LIGHT[15], LIGHT[0]) >= contrast(LIGHT[7], LIGHT[0]));
        assert_eq!((palette(Theme::Light)[0], palette(Theme::Strong)[0]), (LIGHT[0], PALETTE[0]));
    }

    #[test]
    fn painted_cells_are_the_rendered_ones() {
        use wolfos_model::{display_viewport::{Area, Viewport}, paint::{self, Glyphs, Map, Painter}};
        const COLS: usize = 14;
        const ROWS: usize = 4;
        let (width, height) = ((COLS * CELL_W) as u32, (ROWS * CELL_H) as u32);
        let mut term = Terminal::<COLS, ROWS>::new();
        term.feed("Aa\x1b[7mQg\x1b[m \x1b[4mund\x1b[m\r\n\x1b[1;32mşİ€\x1b[44m xy".as_bytes());
        let mut renderer = Renderer::new();
        let mut drawn = vec![0; (width * height) as usize];
        renderer.frame(&mut term, &mut Target { pixels: &mut drawn, width: width as usize, height: height as usize, pitch: width as usize }).unwrap();
        assert!(renderer.cursor().is_some());
        // The desktop's dark theme has colours of its own.
        for pixel in &mut drawn {
            *pixel = NIGHT[PALETTE.iter().position(|colour| colour == pixel).unwrap()];
        }
        let (mut slots, mut samples, mut pool) = (vec![None; paint::SLOTS], vec![0; paint::SAMPLES], vec![0; paint::POOL]);
        let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
        let map = Map::new(Viewport::scaled(640, 480, 100).unwrap(), 0, 0);
        for (tile_w, tile_h) in [(width, height), (7, 5), (33, 10)] {
            for (x, y) in (0..height).step_by(tile_h as usize).flat_map(|y| (0..width).step_by(tile_w as usize).map(move |x| (x, y))) {
                let (w, h) = (tile_w.min(width - x), tile_h.min(height - y));
                let mut tile = vec![0; (w * h) as usize];
                let mut painter = Painter::new(&mut tile, map, Area { x, y, width: w, height: h }, &mut glyphs).unwrap();
                painter.enter(0, 0, width, height);
                paint(&term, renderer.cursor(), (PALETTE[0], Theme::Dark, palette(Theme::Dark)), (CELL_W as u32, CELL_H as u32), &mut painter);
                for (row, line) in tile.chunks(w as usize).enumerate() {
                    let at = (y as usize + row) * width as usize + x as usize;
                    assert_eq!(line, &drawn[at..at + w as usize], "{x},{y} row {row}");
                }
            }
        }
    }

    const COLS: usize = 8;
    const ROWS: usize = 3;
    const W: usize = COLS * CELL_W + 3;
    const H: usize = ROWS * CELL_H + 2;
    const PITCH: usize = W + 5;
    const CANARY: u32 = 0x1234_5678;

    fn buffer() -> Vec<u32> {
        vec![CANARY; PITCH * H]
    }

    fn target(pixels: &mut [u32]) -> Target<'_> {
        Target {
            width: W,
            height: H,
            pitch: PITCH,
            pixels,
        }
    }

    /// The glyph read back from the pixels of one cell.
    fn read_cell(pixels: &[u32], row: usize, col: usize, fg: u32) -> [u8; CELL_H] {
        read_cell_pitch(pixels, PITCH, row, col, fg)
    }

    fn read_cell_pitch(pixels: &[u32], pitch: usize, row: usize, col: usize, fg: u32) -> [u8; CELL_H] {
        let mut out = [0u8; CELL_H];
        for (y, bits) in out.iter_mut().enumerate() {
            for x in 0..CELL_W {
                if pixels[(row * CELL_H + y) * pitch + col * CELL_W + x] == fg {
                    *bits |= 0x20 >> x;
                }
            }
        }
        out
    }

    fn expected(ch: u8) -> [u8; CELL_H] {
        expected_rows(glyph(ch))
    }

    fn expected_rows(glyph: &[u8; GLYPH_ROWS]) -> [u8; CELL_H] {
        let mut rows = [0; CELL_H];
        for (out, row) in rows.iter_mut().zip(glyph) {
            *out = row << 1;
        }
        rows
    }

    #[test]
    fn every_printable_byte_has_its_own_glyph_inside_the_cell() {
        let mut seen = std::collections::HashSet::new();
        for ch in 0x21u8..0x7f {
            let g = glyph(ch);
            assert!(g.iter().all(|row| *row < 0x20), "{}", ch as char);
            assert!(g.iter().any(|row| *row != 0), "{}", ch as char);
            assert!(seen.insert(*g), "{} repeats a glyph", ch as char);
            let descends = g[7] != 0 || g[8] != 0;
            assert_eq!(descends, b",;gjpqy|".contains(&ch), "{}", ch as char);
        }
        assert_eq!(glyph(b' '), &[0; GLYPH_ROWS]);
        for ch in [0u8, 0x1f, 0x7f, 0x80, 0xff] {
            assert_eq!(glyph(ch), glyph(b'?'));
        }
    }

    #[test]
    fn turkish_letters_have_their_own_glyphs() {
        let ascii: Vec<_> = (0x20u8..0x7f).map(|c| *glyph(c)).collect();
        let mut seen = std::collections::HashSet::new();
        for &(byte, rows) in &LATIN5_GLYPHS {
            assert_eq!(glyph(byte), &rows);
            assert!(rows.iter().all(|row| *row < 0x20), "{byte:#x}");
            assert!(!ascii.contains(&rows), "{byte:#x} repeats an ASCII glyph");
            assert!(seen.insert(rows), "{byte:#x} repeats a glyph");
            let descends = rows[7] != 0 || rows[8] != 0;
            // Cedillas on Ç Ş ç ş, and the tail of ğ.
            assert_eq!(
                descends,
                [0xc7, 0xde, 0xe7, 0xfe, 0xf0].contains(&byte),
                "{byte:#x}"
            );
        }
        assert!(LATIN5_GLYPHS.windows(2).all(|w| w[0].0 < w[1].0));
        // Every Turkish letter is there, circumflexed vowels included.
        for byte in [
            0xc7, 0xd0, 0xd6, 0xdc, 0xdd, 0xde, 0xe7, 0xf0, 0xf6, 0xfc, 0xfd, 0xfe, 0xc2, 0xca,
            0xce, 0xd4, 0xdb, 0xe2, 0xea, 0xee, 0xf4, 0xfb,
        ] {
            assert_ne!(glyph(byte), glyph(b'?'), "{byte:#x}");
        }
        // Dotless and dotted i differ only in the dot.
        let (i, dotless) = (glyph(b'i'), glyph(0xfd));
        assert_ne!(i[0], 0);
        assert_eq!(dotless[0], 0);
        assert_eq!(i[1..], dotless[1..]);
        // Accented capitals keep their accent above the letter's body.
        for byte in [0xd0, 0xd6, 0xdc, 0xdd] {
            assert_ne!(glyph(byte)[0], 0, "{byte:#x}");
        }
        // Circumflexed vowels wear the '^' hat in their top two rows.
        let hat = &glyph(b'^')[..2];
        for byte in [0xc2, 0xca, 0xce, 0xd4, 0xdb, 0xe2, 0xea, 0xee, 0xf4, 0xfb] {
            assert_eq!(&glyph(byte)[..2], hat, "{byte:#x}");
        }
        // The small ones keep their plain letter's body below the hat.
        for (byte, plain) in [(0xe2, b'a'), (0xea, b'e'), (0xfb, b'u')] {
            assert_eq!(glyph(byte)[2..], glyph(plain)[2..], "{byte:#x}");
        }
        assert_eq!(glyph(0xee)[2..], glyph(0xfd)[2..]);
        assert_eq!(glyph(0xa0), glyph(b' '));
        for byte in [0x80, 0x9f, 0xa1, 0xbd, 0xff] {
            assert_eq!(glyph(byte), glyph(b'?'), "{byte:#x}");
        }
    }

    #[test]
    fn greek_and_cyrillic_alphabets_have_visible_glyphs() {
        for ch in "ΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩαβγδεζηθικλμνξοπρσςτυφχψω\
                   АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ\
                   абвгдеёжзийклмнопрстуфхцчшщъыьэюяЄєІіЇїҐґЎў€₺←→↑↓✓\
                   ΆΈΉΊΌΎΏάέήίόύώΪΫϊϋΐΰÀÁÄÃÅÈÉËÌÍÏÑÒÓÕÙÚÝŸàáäãåèëìíïñòóõùúýÿÆæŒœØøÐðÞþß".chars() {
            let rows = unicode_glyph(ch);
            assert!(![*glyph(b'?'), MISSING, BROKEN].contains(&rows), "{ch} has no bitmap");
            assert!(rows.iter().all(|&row| row < 32), "{ch} spills out of its cell");
            assert!(rows.iter().any(|&row| row != 0));
        }
        assert_ne!(unicode_glyph('Ω'), unicode_glyph('Ж'));
        assert_ne!(unicode_glyph('я'), unicode_glyph('π'));
        for ch in ['漢', '😀'] {
            assert_eq!(unicode_glyph(ch), MISSING);
        }
        assert_eq!(unicode_glyph('\u{fffd}'), BROKEN);
        // Nothing a person types looks like either of them.
        for ch in (' '..='~').chain("αωАяéİş".chars()) {
            assert!(![MISSING, BROKEN].contains(&unicode_glyph(ch)), "{ch}");
        }
    }

    #[test]
    fn unicode_uses_real_pixels_and_preserves_unsupported_scalars() {
        let mut term = Terminal::<COLS, ROWS>::new();
        term.feed("ΩЖяπ€漢😀\x1b[?25l".as_bytes());
        let mut pixels = buffer();
        Renderer::new().frame(&mut term, &mut target(&mut pixels)).unwrap();
        // Known bit patterns at their respective screen coordinates.
        for (col, rows) in [
            [14,17,17,17,10,10,27,0,0],
            [21,21,14,4,14,21,21,0,0],
            [0,0,0,15,17,15,9,0,0],
            [0,0,0,31,10,10,10,0,0],
            [7,8,30,8,30,8,7,0,0],
        ].into_iter().enumerate() {
            let mut expected = [0; CELL_H];
            for (out, row) in expected.iter_mut().zip(rows) {
                *out = row << 1;
            }
            assert_eq!(read_cell(&pixels, 0, col, PALETTE[7]), expected);
        }
        // Wide characters take two cells: no glyph yet, then a blank. In
        // the last of the 8 columns 😀 has no room: it wraps, the column
        // left blank.
        assert_eq!(term.cell(0, 5).ch(), '漢');
        assert_eq!(term.cell(0, 7).ch(), ' ');
        assert_eq!(term.cell(1, 0).ch(), '😀');
        assert_eq!(read_cell(&pixels, 0, 5, PALETTE[7]), expected_rows(&MISSING));
        assert_eq!(read_cell(&pixels, 0, 6, PALETTE[7]), [0; CELL_H]);
        assert_eq!(read_cell(&pixels, 1, 0, PALETTE[7]), expected_rows(&MISSING));
        assert_eq!(read_cell(&pixels, 1, 1, PALETTE[7]), [0; CELL_H]);
    }

    #[test]
    fn a_resized_terminal_draws_only_its_grid_and_fits_a_smaller_target() {
        let mut term = Terminal::<COLS, ROWS>::new();
        term.feed(b"abcdefgh\x1b[?25l");
        assert!(term.resize(3, 2));
        // Exactly the smaller grid's pixels, untouched beyond them.
        let (w, h) = (3 * CELL_W, 2 * CELL_H);
        let mut pixels = vec![CANARY; w * h + 1];
        let mut small = Target { width: w, height: h, pitch: w, pixels: &mut pixels };
        let mut r = Renderer::new();
        let frame = r.frame(&mut term, &mut small).unwrap();
        assert_eq!(frame, Frame { rows: Rows::of(&[0, 1]), cells: 6 });
        assert!(pixels[..w * h].iter().all(|p| *p != CANARY));
        assert_eq!(pixels[w * h], CANARY);
        assert_eq!(read_cell_pitch(&pixels, w, 0, 2, PALETTE[7]), expected(b'f'), "the line's end, laid out anew");
        assert_eq!(read_cell_pitch(&pixels, w, 1, 0, PALETTE[7]), expected(b'g'));
        assert_eq!(read_cell_pitch(&pixels, w, 1, 2, PALETTE[7]), [0; CELL_H]);
        // Grown back past the target, it no longer fits.
        assert!(term.resize(COLS, ROWS));
        let mut small = Target { width: w, height: h, pitch: w, pixels: &mut pixels };
        assert_eq!(r.frame(&mut term, &mut small).unwrap_err(), Error::TooSmall);
    }

    #[test]
    fn text_is_drawn_cell_by_cell_with_its_colours() {
        let mut term = Terminal::<COLS, ROWS>::new();
        term.feed(b"Ag\x1b[1;32;44mx\x1b[0;7m!\x1b[0;4m_\x1b[m\x1b[?25l");
        let mut pixels = buffer();
        let frame = Renderer::new()
            .frame(&mut term, &mut target(&mut pixels))
            .unwrap();
        assert_eq!(
            frame,
            Frame {
                rows: Rows::of(&[0, 1, 2]),
                cells: (COLS * ROWS) as u32
            }
        );
        let (white, black) = (PALETTE[7], PALETTE[0]);
        assert_eq!(read_cell(&pixels, 0, 0, white), expected(b'A'));
        assert_eq!(read_cell(&pixels, 0, 1, white), expected(b'g'));
        // Bold green on blue becomes bright green.
        assert_eq!(read_cell(&pixels, 0, 2, PALETTE[10]), expected(b'x'));
        assert_eq!(pixels[2 * CELL_W], PALETTE[4]);
        // Inverse: the glyph in black on white.
        assert_eq!(read_cell(&pixels, 0, 3, black), expected(b'!'));
        // Underline fills the last row.
        let mut underlined = expected(b'_');
        underlined[CELL_H - 1] = 0x3f;
        assert_eq!(read_cell(&pixels, 0, 4, white), underlined);
        // Blank cells are the background; padding and the area past the
        // grid are untouched.
        assert_eq!(read_cell(&pixels, 2, 7, white), [0; CELL_H]);
        assert!(pixels[..COLS * CELL_W].iter().all(|p| *p != CANARY));
        for y in 0..H {
            for x in 0..PITCH {
                let inside = x < COLS * CELL_W && y < ROWS * CELL_H;
                assert_eq!(pixels[y * PITCH + x] == CANARY, !inside, "{x},{y}");
            }
        }
    }

    #[test]
    fn only_changed_rows_and_the_cursor_rows_are_redrawn() {
        let mut term = Terminal::<COLS, ROWS>::new();
        let mut pixels = buffer();
        let mut renderer = Renderer::new();
        renderer.frame(&mut term, &mut target(&mut pixels)).unwrap();
        // The cursor is an inverted block at (0, 0).
        assert_eq!(read_cell(&pixels, 0, 0, PALETTE[7]), [0x3f; CELL_H]);
        assert_eq!(
            renderer.frame(&mut term, &mut target(&mut pixels)).unwrap(),
            Frame::default()
        );

        term.feed(b"\x1b[3;2H");
        let frame = renderer.frame(&mut term, &mut target(&mut pixels)).unwrap();
        assert_eq!(frame.rows, Rows::of(&[0, 2]));
        assert_eq!(read_cell(&pixels, 0, 0, PALETTE[7]), [0; CELL_H]);
        assert_eq!(read_cell(&pixels, 2, 1, PALETTE[7]), [0x3f; CELL_H]);

        // Typing on the cursor's row redraws that row only.
        let row1 = pixels[CELL_H * PITCH..2 * CELL_H * PITCH].to_vec();
        term.feed(b"Z");
        assert_eq!(
            renderer
                .frame(&mut term, &mut target(&mut pixels))
                .unwrap()
                .rows,
            Rows::of(&[2])
        );
        assert_eq!(read_cell(&pixels, 2, 1, PALETTE[7]), expected(b'Z'));
        assert_eq!(&pixels[CELL_H * PITCH..2 * CELL_H * PITCH], &row1[..]);

        // Hiding the cursor redraws its row and leaves no block behind.
        term.feed(b"\x1b[?25l");
        renderer.frame(&mut term, &mut target(&mut pixels)).unwrap();
        assert_eq!(read_cell(&pixels, 2, 2, PALETTE[7]), [0; CELL_H]);
    }

    #[test]
    fn incremental_frames_match_a_full_redraw() {
        let mut seed = 0x0123_4567_89ab_cdefu64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let alphabet = b"\x1b[;0123456789HJKmACDLMSTr?25lh\r\n\x08\tAbgy_!";
        for _ in 0..100 {
            let mut term = Terminal::<COLS, ROWS>::new();
            let mut renderer = Renderer::new();
            let mut pixels = buffer();
            for _ in 0..40 {
                for _ in 0..(next() % 12) {
                    let n = next();
                    term.feed(&[alphabet[n as usize % alphabet.len()]]);
                }
                renderer.frame(&mut term, &mut target(&mut pixels)).unwrap();
            }
            // Every cell of the same terminal drawn from scratch.
            let mut fresh = buffer();
            let (row, col) = term.cursor();
            let visible = term.cursor_visible();
            let mut full = Target {
                width: W,
                height: H,
                pitch: PITCH,
                pixels: &mut fresh,
            };
            for r in 0..ROWS {
                for c in 0..COLS {
                    draw_cell(
                        &mut full,
                        r,
                        c,
                        term.cell(r, c),
                        visible && (r, c) == (row, col),
                    );
                }
            }
            assert_eq!(pixels, fresh);
        }
    }

    #[test]
    fn a_target_that_cannot_hold_the_grid_is_refused() {
        let mut term = Terminal::<COLS, ROWS>::new();
        let mut pixels = buffer();
        let mut r = Renderer::new();
        let mut short = Target {
            width: W,
            height: H,
            pitch: PITCH,
            pixels: &mut pixels[..PITCH * H - 1],
        };
        assert_eq!(
            r.frame(&mut term, &mut short).unwrap_err(),
            Error::InvalidTarget
        );
        let mut narrow_pitch = Target {
            width: W,
            height: H,
            pitch: W - 1,
            pixels: &mut pixels,
        };
        assert_eq!(
            r.frame(&mut term, &mut narrow_pitch).unwrap_err(),
            Error::InvalidTarget
        );
        let mut small = Target {
            width: COLS * CELL_W - 1,
            height: H,
            pitch: PITCH,
            pixels: &mut pixels,
        };
        assert_eq!(r.frame(&mut term, &mut small).unwrap_err(), Error::TooSmall);
        let mut huge = Target {
            width: 1,
            height: usize::MAX,
            pitch: 2,
            pixels: &mut pixels,
        };
        assert_eq!(
            r.frame(&mut term, &mut huge).unwrap_err(),
            Error::InvalidTarget
        );
        // Nothing was drawn and the dirty rows are still pending.
        assert!(pixels.iter().all(|p| *p == CANARY));
        assert_eq!(term.take_dirty(), Rows::of(&[0, 1, 2]));
    }

    #[test]
    fn published_image_changes_only_the_euro_glyph() {
        let mut pixels = vec![0u32; scene::PIXELS];
        scene::render(&mut pixels).unwrap();
        let euro = [7, 8, 30, 8, 30, 8, 7, 0, 0, 0];
        let old_placeholder = [14, 17, 1, 2, 4, 0, 4, 0, 0, 0];
        let (foreground, background) = (0xffaa_aaaau32, 0xff00_0000u32);
        let mut changed = 0;
        // This particular rendered cell remains outside the later
        // scroll/erase region. Independently check its full 6x10 pixels,
        // then undo just this intentional difference in the final image.
        for y in 0..CELL_H {
            for x in 0..CELL_W {
                let i = (3 * CELL_H + y) * scene::WIDTH + 11 * CELL_W + x;
                let mask = 0x10 >> x;
                let new = if euro[y] & mask != 0 { foreground } else { background };
                let old = if old_placeholder[y] & mask != 0 { foreground } else { background };
                assert_eq!(pixels[i], new, "euro pixel {x},{y}");
                if new != old {
                    changed += 1;
                }
                pixels[i] = old;
            }
        }
        assert_eq!(changed, 18);
        // With just the old fallback restored, the entire screen must
        // match the original, pre-Unicode golden image bit for bit.
        assert_eq!(scene::fnv(&pixels), 0x1fd1_db4b_1995_69d5);
    }

    #[test]
    fn the_published_session_renders_to_the_published_image() {
        let mut pixels = vec![0u32; scene::PIXELS];
        let (frames, cells) = scene::render(&mut pixels).unwrap();
        let fnv = scene::fnv(&pixels);
        assert_eq!(
            (fnv, frames, cells),
            (scene::FNV, scene::FRAMES, scene::CELLS)
        );
        // Incremental frames drew fewer cells than nine full redraws.
        assert!(cells < scene::FRAMES * (scene::COLS * scene::ROWS) as u32);
        // Some text in several colours reached the image.
        let mut colours: Vec<u32> = pixels.clone();
        colours.sort_unstable();
        colours.dedup();
        assert!(colours.len() >= 6, "{colours:x?}");
        // The FNV-1a vector for "a" as one little-endian pixel.
        let mut f = scene::Fnv::new();
        f.pixels(&[0x61]);
        let mut expect = 0xcbf2_9ce4_8422_2325u64;
        for byte in [0x61u8, 0, 0, 0] {
            expect = (expect ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        assert_eq!(f.0, expect);
    }

    #[test]
    fn what_a_german_keyboard_types_has_its_own_glyph() {
        let unknown = MISSING;
        for c in "äöüÄÖÜß§°´²³µ€áéíóúýàèìòùâêîôûÁÉÍÓÚÝÀÈÌÒÙÂÊÎÔÛ^`~{}[]|\\@".chars() {
            assert_ne!(unicode_glyph(c), unknown, "{c} has no glyph");
        }
        // Each new sign is its own shape.
        let signs: Vec<_> = "§´²³".chars().map(unicode_glyph).collect();
        for (i, a) in signs.iter().enumerate() {
            assert!(signs[i + 1..].iter().all(|b| b != a));
            assert_ne!(*a, [0; GLYPH_ROWS]);
        }
        assert_eq!(unicode_glyph('µ'), unicode_glyph('μ'));
    }
}
