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
/// The narrowest frame: room for the title's first letter and both buttons.
pub const MIN_WIDTH: u32 = BORDER + TEXT_X + CELL_W as u32 + 3 * BUTTON_GAP + 2 * BUTTON + BORDER;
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

/// Write up to `room` characters of `bytes` with their top-left corner at
/// (`x`, `y`), one 6-pixel column each, lit pixels only. Characters
/// outside printable ASCII show as `?`. The caller makes sure the text fits.
pub fn text(pixels: &mut [u32], pitch: u32, x: u32, y: u32, bytes: &[u8], room: usize, colour: u32) {
    for (n, &ch) in bytes.iter().take(room).enumerate() {
        let ch = if (0x20..0x7f).contains(&ch) { ch } else { b'?' };
        let x0 = x + (n * CELL_W) as u32;
        for (dy, bits) in glyph(ch).iter().enumerate() {
            let line = (y + dy as u32) * pitch;
            for dx in 0..GLYPH_COLS as u32 {
                if bits & (0x10 >> dx) != 0 {
                    pixels[(line + x0 + dx) as usize] = colour;
                }
            }
        }
    }
}

/// The frame's size around content of `width` x `height`.
pub const fn outer(width: u32, height: u32) -> (u32, u32) {
    (width + 2 * BORDER, height + TITLE_H + BORDER)
}

/// Where the content sits inside its frame.
pub const OFFSET: (i32, i32) = (BORDER as i32, TITLE_H as i32);

/// Side of the square title-bar buttons, and their gap.
pub const BUTTON: u32 = 12;
const BUTTON_GAP: u32 = 2;
const BUTTON_Y: u32 = (TITLE_H - BUTTON) / 2;

/// What a press on a frame lands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The bar itself: a press there starts a move.
    Title,
    Minimize,
    Close,
    Border,
}

/// The left edge of a title-bar button in a frame `width` wide: close at
/// the right end, minimise left of it.
const fn button_x(part: Part, width: u32) -> u32 {
    let close = width - BORDER - BUTTON_GAP - BUTTON;
    match part {
        Part::Minimize => close - BUTTON_GAP - BUTTON,
        _ => close,
    }
}

/// The part of a frame `width` x `height` at frame coordinates (`x`, `y`).
pub fn part(x: i32, y: i32, width: u32, height: u32) -> Option<Part> {
    if x < 0 || y < 0 || x as u32 >= width || y as u32 >= height {
        return None;
    }
    let (x, y) = (x as u32, y as u32);
    if y >= TITLE_H {
        return Some(Part::Border);
    }
    for button in [Part::Close, Part::Minimize] {
        let bx = button_x(button, width);
        if (bx..bx + BUTTON).contains(&x) && (BUTTON_Y..BUTTON_Y + BUTTON).contains(&y) {
            return Some(button);
        }
    }
    Some(Part::Title)
}

/// Whether a point in frame coordinates is on the title bar, where a press
/// starts a move.
#[cfg(test)]
pub fn on_title(x: i32, y: i32, width: u32) -> bool {
    part(x, y, width, TITLE_H + BORDER) == Some(Part::Title)
}

/// The title bar's colour, for tests.
#[cfg(test)]
pub const fn title_colour(focused: bool) -> u32 {
    if focused { ACTIVE.title } else { INACTIVE.title }
}

/// Draw a whole frame of `width` x `height` (its outer size) into
/// `pixels`, `pitch` pixels to a row. The inside, which the content
/// covers, is filled with the edge colour so the frame stays opaque.
/// Characters outside printable ASCII show as `?`; a title too long for
/// the bar is cut. Returns `None` if the buffer or size is unusable.
pub fn draw(pixels: &mut [u32], width: u32, height: u32, pitch: u32, title: &[u8], focused: bool) -> Option<()> {
    if width < MIN_WIDTH || height < TITLE_H + BORDER || pitch < width {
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
    // The title stops before the buttons.
    let room = (button_x(Part::Minimize, width).saturating_sub(TEXT_X + BUTTON_GAP) / CELL_W as u32) as usize;
    for button in [Part::Minimize, Part::Close] {
        let x0 = button_x(button, width);
        for dy in 0..BUTTON {
            let line = ((BUTTON_Y + dy) * pitch + x0) as usize;
            for dx in 0..BUTTON {
                let edge = dx == 0 || dy == 0 || dx == BUTTON - 1 || dy == BUTTON - 1;
                // Close is an X, minimise a bar along the bottom.
                let mark = match button {
                    Part::Close => (3..BUTTON - 3).contains(&dx) && (dx == dy || dx + dy == BUTTON - 1),
                    _ => (3..BUTTON - 3).contains(&dx) && dy == BUTTON - 4,
                };
                pixels[line + dx as usize] = if edge || mark { colours.text } else { colours.title };
            }
        }
    }
    text(pixels, pitch, TEXT_X, TEXT_Y, title, room, colours.text);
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
        assert!(!on_title(W as i32 - 5, 6, W));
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
            .filter(|&(x, y)| x < button_x(Part::Minimize, W) && at(&p, x, y) == ACTIVE.text)
            .collect();
        assert!(!lit.is_empty());
        assert!(lit.iter().all(|&(x, y)| (TEXT_X..TEXT_X + 5).contains(&x) && (TEXT_Y..TEXT_Y + 9).contains(&y)));
        // A title wider than the bar stops at its edge.
        let long = [b'W'; 64];
        let p = frame(&long, false);
        let last_x = (0..TITLE_H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .filter(|&(x, y)| x < button_x(Part::Minimize, W) && at(&p, x, y) == INACTIVE.text)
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
        assert_eq!(draw(&mut p, MIN_WIDTH - 1, H, W, b"x", true), None);
        assert!(draw(&mut p, MIN_WIDTH, H, W, b"x", true).is_some());
        assert_eq!(draw(&mut p, W, H, W - 1, b"x", true), None);
        // A wider pitch leaves the padding alone.
        let mut wide = vec![7u32; (130 * H) as usize];
        draw(&mut wide, W, H, 130, b"x", true).unwrap();
        assert_eq!(wide[(130 * 5 + 125) as usize], 7);
    }

    #[test]
    fn presses_find_the_buttons_the_bar_and_the_border() {
        let close = button_x(Part::Close, W) as i32;
        let minimize = button_x(Part::Minimize, W) as i32;
        assert_eq!(close, W as i32 - 1 - 2 - 12);
        assert_eq!(minimize, close - 14);
        assert_eq!(part(close, BUTTON_Y as i32, W, H), Some(Part::Close));
        assert_eq!(part(close + 11, BUTTON_Y as i32 + 11, W, H), Some(Part::Close));
        assert_eq!(part(minimize + 5, 6, W, H), Some(Part::Minimize));
        // The gaps and the rows above and below the buttons are bar.
        assert_eq!(part(close - 1, 6, W, H), Some(Part::Title));
        assert_eq!(part(close, BUTTON_Y as i32 - 1, W, H), Some(Part::Title));
        assert_eq!(part(close, (BUTTON_Y + BUTTON) as i32, W, H), Some(Part::Title));
        assert_eq!(part(3, 3, W, H), Some(Part::Title));
        assert_eq!(part(3, TITLE_H as i32, W, H), Some(Part::Border));
        assert_eq!(part(W as i32 - 1, H as i32 - 1, W, H), Some(Part::Border));
        assert_eq!(part(W as i32, 3, W, H), None);
        assert_eq!(part(3, H as i32, W, H), None);
        assert_eq!(part(-1, 3, W, H), None);
    }

    #[test]
    fn the_buttons_are_drawn_and_the_title_stops_before_them() {
        let p = frame(&[b'W'; 64], true);
        let close = button_x(Part::Close, W);
        let minimize = button_x(Part::Minimize, W);
        // Outlined boxes with their marks.
        assert_eq!(at(&p, close, BUTTON_Y), ACTIVE.text);
        assert_eq!(at(&p, close + 3, BUTTON_Y + 3), ACTIVE.text);
        assert_eq!(at(&p, close + 8, BUTTON_Y + 3), ACTIVE.text);
        assert_eq!(at(&p, close + 5, BUTTON_Y + 3), ACTIVE.title);
        assert_eq!(at(&p, minimize + 5, BUTTON_Y + BUTTON - 4), ACTIVE.text);
        assert_eq!(at(&p, minimize + 5, BUTTON_Y + 3), ACTIVE.title);
        // No title pixel lands on or after the minimise button's gap.
        for y in 0..TITLE_H {
            for x in minimize - BUTTON_GAP..minimize {
                assert_eq!(at(&p, x, y), if y == 0 { ACTIVE.edge } else { ACTIVE.title }, "{x},{y}");
            }
        }
    }
}
