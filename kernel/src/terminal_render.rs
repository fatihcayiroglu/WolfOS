//! WolfTerminal renderer (P5): draws a `terminal::Terminal` grid into a
//! 32-bit pixel buffer, such as a compositor window, one character cell at
//! a time, redrawing only the rows that changed and the rows the cursor
//! left or entered.
//!
//! The font is WolfOS's own 5x9 bitmap set for printable ASCII (rows 0-6
//! for capitals and x-height, rows 7-8 for descenders), drawn in a 6x10
//! cell. Bold uses the bright colour, inverse swaps colours, underline
//! fills the cell's last row, and the cursor is an inverted block.

#[cfg(test)]
#[path = "terminal.rs"]
pub mod terminal;
#[cfg(not(test))]
use crate::terminal;

use terminal::{BOLD, Cell, INVERSE, Terminal, UNDERLINE};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The buffer is smaller than its geometry, or the pitch is short.
    InvalidTarget,
    /// The grid doesn't fit the target.
    TooSmall,
}

pub struct Target<'a> {
    pub width: usize,
    pub height: usize,
    /// Pixels per row.
    pub pitch: usize,
    pub pixels: &'a mut [u32],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub rows: u64,
    pub cells: u32,
}

/// Remembers where the cursor was drawn, so moving it redraws both rows.
#[derive(Default)]
pub struct Renderer {
    drawn_cursor: Option<(usize, usize)>,
}

impl Renderer {
    #[cfg(any(test, feature = "qemu-stdvga-terminal-smoke"))]
    pub fn new() -> Self {
        Self::default()
    }

    /// Draw every row that changed since the last frame.
    pub fn frame<const COLS: usize, const ROWS: usize>(
        &mut self,
        term: &mut Terminal<COLS, ROWS>,
        target: &mut Target<'_>,
    ) -> Result<Frame, Error> {
        check::<COLS, ROWS>(target)?;
        let cursor = term.cursor_visible().then(|| term.cursor());
        let mut rows = term.take_dirty();
        for (row, _) in [self.drawn_cursor, cursor].into_iter().flatten() {
            if self.drawn_cursor != cursor {
                rows |= 1 << row;
            }
        }
        let mut frame = Frame { rows, cells: 0 };
        for row in (0..ROWS).filter(|row| rows & (1 << row) != 0) {
            for col in 0..COLS {
                let inverted = cursor == Some((row, col));
                draw_cell(target, row, col, term.cell(row, col), inverted);
                frame.cells += 1;
            }
        }
        self.drawn_cursor = cursor;
        Ok(frame)
    }
}

fn check<const COLS: usize, const ROWS: usize>(target: &Target<'_>) -> Result<(), Error> {
    let needed = target
        .pitch
        .checked_mul(target.height)
        .ok_or(Error::InvalidTarget)?;
    if target.pitch < target.width || target.pixels.len() < needed {
        return Err(Error::InvalidTarget);
    }
    if COLS * CELL_W > target.width || ROWS * CELL_H > target.height {
        return Err(Error::TooSmall);
    }
    Ok(())
}

/// Foreground and background for a cell.
pub fn colours(cell: Cell, cursor: bool) -> (u32, u32) {
    let mut fg = cell.fg & 15;
    if cell.attrs & BOLD != 0 && fg < 8 {
        fg += 8;
    }
    let (mut fg, mut bg) = (PALETTE[usize::from(fg)], PALETTE[usize::from(cell.bg & 15)]);
    if (cell.attrs & INVERSE != 0) != cursor {
        core::mem::swap(&mut fg, &mut bg);
    }
    (fg, bg)
}

fn draw_cell(target: &mut Target<'_>, row: usize, col: usize, cell: Cell, cursor: bool) {
    let (fg, bg) = colours(cell, cursor);
    let rows = glyph(cell.ch);
    let underline = cell.attrs & UNDERLINE != 0;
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

    pub const FNV: u64 = 0x1fd1_db4b_1995_69d5;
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
        let mut out = [0u8; CELL_H];
        for (y, bits) in out.iter_mut().enumerate() {
            for x in 0..CELL_W {
                if pixels[(row * CELL_H + y) * PITCH + col * CELL_W + x] == fg {
                    *bits |= 0x20 >> x;
                }
            }
        }
        out
    }

    fn expected(ch: u8) -> [u8; CELL_H] {
        let mut out = [0u8; CELL_H];
        for (o, g) in out.iter_mut().zip(glyph(ch)) {
            *o = g << 1;
        }
        out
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
                rows: 0b111,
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
        assert_eq!(frame.rows, 0b101);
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
            0b100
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
        assert_eq!(term.take_dirty(), 0b111);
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
}
