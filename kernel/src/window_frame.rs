//! Window frames for the desktop (ADR-0329): a title bar and a one-pixel
//! border, drawn into their own compositor window that sits right below
//! the application window it frames. Pure: no devices, no allocation.
//!
//! Text uses WolfTerminal's 5x9 glyphs, one 6-pixel column per character.

#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;

#[cfg(not(test))]
use crate::terminal_render;
use terminal_render::{CELL_W, GLYPH_COLS, GLYPH_ROWS, glyph};

/// Height of the title bar, border included.
pub const TITLE_H: u32 = 16;
/// Width of the border on the left, right and bottom.
pub const BORDER: u32 = 1;
/// Left margin of the title text.
const TEXT_X: u32 = 6;
const TEXT_Y: u32 = (TITLE_H - GLYPH_ROWS as u32) / 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Colours {
    edge: u32,
    title: u32,
    text: u32,
}

const ACTIVE: Colours = Colours { edge: 0xff5b_8fd6, title: 0xff2f_6db5, text: 0xffff_ffff };
const INACTIVE: Colours = Colours { edge: 0xff4a_505c, title: 0xff3a_3f4a, text: 0xffa8_aeb8 };

/// The frame's size around content of `width` x `height`.
pub const fn outer(width: u32, height: u32) -> (u32, u32) {
    (width + 2 * BORDER, height + TITLE_H + BORDER)
}

/// Where the content sits inside its frame.
pub const OFFSET: (i32, i32) = (BORDER as i32, TITLE_H as i32);

/// Whether a point in frame coordinates is on the title bar, where a press
/// starts a move.
pub const fn on_title(x: i32, y: i32, width: u32) -> bool {
    x >= 0 && y >= 0 && (x as u32) < width && (y as u32) < TITLE_H
}

/// The title text's colour, for tests and for anyone checking a screen.
pub const fn title_colour(focused: bool) -> u32 {
    if focused { ACTIVE.title } else { INACTIVE.title }
}

/// Draw a whole frame of `width` x `height` (its outer size) into
/// `pixels`, `pitch` pixels to a row. The inside, which the content
/// covers, is filled with the edge colour so the frame stays opaque.
/// Characters outside printable ASCII show as `?`; a title too long for
/// the bar is cut. Returns `None` if the buffer or size is unusable.
pub fn draw(pixels: &mut [u32], width: u32, height: u32, pitch: u32, title: &[u8], focused: bool) -> Option<()> {
    if width < 2 * BORDER + TEXT_X || height < TITLE_H + BORDER || pitch < width {
        return None;
    }
    let needed = pitch as usize * (height as usize - 1) + width as usize;
    if pixels.len() < needed {
        return None;
    }
    let colours = if focused { ACTIVE } else { INACTIVE };
    for y in 0..height {
        let row = &mut pixels[(y * pitch) as usize..(y * pitch + width) as usize];
        row.fill(colours.edge);
        if (1..TITLE_H).contains(&y) {
            row[BORDER as usize..(width - BORDER) as usize].fill(colours.title);
        }
    }
    let room = ((width - BORDER).saturating_sub(TEXT_X) / CELL_W as u32) as usize;
    for (n, &ch) in title.iter().take(room).enumerate() {
        let ch = if (0x20..0x7f).contains(&ch) { ch } else { b'?' };
        let x0 = TEXT_X + (n * CELL_W) as u32;
        for (dy, bits) in glyph(ch).iter().enumerate() {
            let y = TEXT_Y + dy as u32;
            for dx in 0..GLYPH_COLS as u32 {
                if bits & (0x10 >> dx) != 0 {
                    pixels[(y * pitch + x0 + dx) as usize] = colours.text;
                }
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 120;
    const H: u32 = 60;

    fn frame(title: &[u8], focused: bool) -> Vec<u32> {
        let mut pixels = vec![0u32; (W * H) as usize];
        draw(&mut pixels, W, H, W, title, focused).unwrap();
        pixels
    }

    fn at(p: &[u32], x: u32, y: u32) -> u32 {
        p[(y * W + x) as usize]
    }

    #[test]
    fn sizes_and_offsets() {
        assert_eq!(outer(600, 400), (602, 417));
        assert_eq!(OFFSET, (1, 16));
        assert!(on_title(0, 0, W));
        assert!(on_title(W as i32 - 1, TITLE_H as i32 - 1, W));
        assert!(!on_title(0, TITLE_H as i32, W));
        assert!(!on_title(-1, 3, W));
        assert!(!on_title(W as i32, 3, W));
    }

    #[test]
    fn the_border_and_bar_take_the_focus_colours() {
        for (focused, c) in [(true, ACTIVE), (false, INACTIVE)] {
            let p = frame(b"", focused);
            assert_eq!(at(&p, 0, 0), c.edge);
            assert_eq!(at(&p, W - 1, H - 1), c.edge);
            assert_eq!(at(&p, 0, 30), c.edge);
            assert_eq!(at(&p, 1, 1), c.title);
            assert_eq!(at(&p, W - 2, TITLE_H - 1), c.title);
            // The inside is opaque edge colour, covered by the content.
            assert_eq!(at(&p, 50, 30), c.edge);
            assert!(p.iter().all(|&px| px >> 24 == 0xff));
        }
        assert_ne!(title_colour(true), title_colour(false));
    }

    #[test]
    fn the_title_is_drawn_in_the_bar_and_cut_to_fit() {
        let p = frame(b"A", true);
        let lit: Vec<(u32, u32)> = (0..TITLE_H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&p, x, y) == ACTIVE.text)
            .collect();
        assert!(!lit.is_empty());
        assert!(lit.iter().all(|&(x, y)| (TEXT_X..TEXT_X + 5).contains(&x) && (TEXT_Y..TEXT_Y + 9).contains(&y)));
        // A title wider than the bar stops at its edge.
        let long = [b'W'; 64];
        let p = frame(&long, false);
        let last_x = (0..TITLE_H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&p, x, y) == INACTIVE.text)
            .map(|(x, _)| x)
            .max()
            .unwrap();
        assert!(last_x < W - BORDER);
        // Control and non-ASCII bytes draw as '?', the same as '?'.
        assert_eq!(frame(b"\x07", true), frame(b"?", true));
        assert_eq!(frame(&[0xfe], true), frame(b"?", true));
    }

    #[test]
    fn unusable_sizes_are_refused() {
        let mut small = vec![0u32; 10];
        assert_eq!(draw(&mut small, W, H, W, b"x", true), None);
        let mut p = vec![0u32; (W * H) as usize];
        assert_eq!(draw(&mut p, W, TITLE_H, W, b"x", true), None);
        assert_eq!(draw(&mut p, 4, H, 4, b"x", true), None);
        assert_eq!(draw(&mut p, W, H, W - 1, b"x", true), None);
        // A wider pitch leaves the padding alone.
        let mut wide = vec![7u32; (130 * H) as usize];
        draw(&mut wide, W, H, 130, b"x", true).unwrap();
        assert_eq!(wide[(130 * 5 + 125) as usize], 7);
    }
}
