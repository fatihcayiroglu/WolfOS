//! Window frames for the desktop (ADR-0329): a title bar and a one-pixel
//! border, drawn into their own compositor window that sits right below
//! the application window it frames. Pure: no devices, no allocation.
//!
//! Text uses WolfTerminal's 5x9 glyphs, one 6-pixel column per character.
//!
//! A resizable frame (ADR-0333) adds a maximise button between minimise
//! and close and a grip strip along the bottom: a press there, or on the
//! right edge, starts a resize.

#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;

#[cfg(not(test))]
use crate::terminal_render;
use terminal_render::{CELL_W, GLYPH_ROWS, glyph, has_glyph, paint_glyph, unicode_glyph};
use wolfos_model::paint::{Painter, Pattern};
use wolfos_model::unicode_text;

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

/// What shows between a window's edge and its content where the scale
/// leaves a pixel to neither.
const INSIDE: u32 = 0xff00_0000;

/// The most cells of text a bar shows.
const TEXT: usize = 256;

/// Write as much of `bytes`, as text, as `room` cells hold, its top-left
/// corner at (`x`, `y`), on the colour `ground`; the cells it takes.
pub fn text(painter: &mut Painter<'_, '_>, x: i32, y: i32, bytes: &[u8], room: usize, (colour, ground): (u32, u32)) -> usize {
    // Everything here is one line of a few words: plain ones need no more.
    if bytes.iter().all(|ch| (0x20..0x7f).contains(ch)) {
        for (n, &ch) in bytes.iter().take(room).enumerate() {
            paint_glyph(painter, x + (n * CELL_W) as i32, y, glyph(ch), colour);
        }
        return bytes.len().min(room);
    }
    let mut line = ['\0'; TEXT];
    let mut count = 0;
    for (to, ch) in line.iter_mut().zip(unicode_text::shown(bytes)) {
        *to = ch;
        count += 1;
    }
    let mut setter = painter.take_typesetter();
    if let Some(setter) = &mut setter {
        setter.begin();
    }
    let (mut from, mut used) = (0, 0);
    while from < count {
        let mut clusters = unicode_text::Clusters::new();
        let next = line[from..count].iter().enumerate().position(|(n, &ch)| clusters.begins(ch) && n != 0);
        let to = next.map_or(count, |n| from + n);
        let cells = unicode_text::cluster_width(line[from..to].iter().copied());
        if used + cells > room {
            break;
        }
        let one = unicode_text::composed(&line[from..to]).filter(|&ch| has_glyph(ch));
        match &mut setter {
            Some(setter) => {
                let cluster = one.as_ref().map_or(&line[from..to], core::slice::from_ref);
                setter.push(cluster, cells as u8, one.is_some(), (colour, ground, false));
            }
            // Without fonts, what there is a design for.
            None if cells != 0 => paint_glyph(painter, x + (used * CELL_W) as i32, y, &unicode_glyph(one.unwrap_or(line[from])), colour),
            None => {}
        }
        (from, used) = (to, used + cells);
    }
    if let Some(setter) = setter {
        setter.arrange();
        setter.draw(painter, x, y, |painter, x, ch, colour| paint_glyph(painter, x, y, &unicode_glyph(ch), colour));
        painter.put_typesetter(setter);
    }
    used
}

/// The frame's size around content of `width` x `height`.
pub const fn outer(width: u32, height: u32) -> (u32, u32) {
    (width + 2 * BORDER, height + TITLE_H + BORDER)
}

/// Height of a resizable frame's bottom strip, its border included.
pub const GRIP: u32 = 5;

/// The size of a resizable frame around content of `width` x `height`.
pub const fn outer_resizable(width: u32, height: u32) -> (u32, u32) {
    (width + 2 * BORDER, height + TITLE_H + GRIP)
}

/// The content size inside a resizable frame of `width` x `height`.
pub const fn inner_resizable(width: u32, height: u32) -> (u32, u32) {
    (width.saturating_sub(2 * BORDER), height.saturating_sub(TITLE_H + GRIP))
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
    /// Only on a resizable frame.
    Maximize,
    Close,
    Border,
    /// A resizable frame's bottom strip or right edge.
    Resize,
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

/// The same for a resizable frame: close, maximise, then minimise.
const fn resizable_button_x(part: Part, width: u32) -> u32 {
    let close = button_x(Part::Close, width);
    match part {
        Part::Maximize => close - BUTTON_GAP - BUTTON,
        Part::Minimize => close - 2 * (BUTTON_GAP + BUTTON),
        _ => close,
    }
}

/// The narrowest resizable frame: one more button than a fixed one.
pub const MIN_RESIZABLE_WIDTH: u32 = MIN_WIDTH + BUTTON_GAP + BUTTON;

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

/// The part of a resizable frame `width` x `height` at frame coordinates
/// (`x`, `y`).
pub fn part_resizable(x: i32, y: i32, width: u32, height: u32) -> Option<Part> {
    if x < 0 || y < 0 || x as u32 >= width || y as u32 >= height {
        return None;
    }
    let (x, y) = (x as u32, y as u32);
    if y >= TITLE_H && (y >= height.saturating_sub(GRIP) || x >= width - BORDER) {
        return Some(Part::Resize);
    }
    if y >= TITLE_H {
        return Some(Part::Border);
    }
    for button in [Part::Close, Part::Maximize, Part::Minimize] {
        let bx = resizable_button_x(button, width);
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

/// The signs on the buttons, six points on a side.
const CLOSE: [u16; 6] = [0b100001, 0b010010, 0b001100, 0b001100, 0b010010, 0b100001];
const MAXIMIZE: [u16; 6] = [0b111111, 0b111111, 0b100001, 0b100001, 0b100001, 0b111111];
const MINIMIZE: [u16; 6] = [0, 0, 0, 0, 0, 0b111111];
/// The three diagonals in a grip strip's corner, as many rows as it has.
const GRIP_MARKS: [u16; GRIP as usize] = [0, 0b000100, 0b001010, 0b010101, 0b101010];

/// Draw a frame of `width` x `height`, its outer size, in the window the
/// painter is at; a resizable one has a maximise button and the grip strip.
/// Characters outside printable ASCII show as `?`; a title too long for the
/// bar is cut. None, with nothing drawn, if the buttons have no room.
pub fn paint(painter: &mut Painter<'_, '_>, width: u32, height: u32, title: &[u8], focused: bool, resizable: bool) -> Option<()> {
    let least = if resizable { (MIN_RESIZABLE_WIDTH, TITLE_H + GRIP) } else { (MIN_WIDTH, TITLE_H + BORDER) };
    if width < least.0 || height < least.1 {
        return None;
    }
    let colours = if focused { ACTIVE } else { INACTIVE };
    let (w, h) = (width as i32, height as i32);
    painter.fill(0, 0, width, height, INSIDE);
    painter.fill(0, 0, width, TITLE_H, colours.title);
    if resizable {
        painter.fill(0, h - GRIP as i32, width, GRIP, colours.edge);
    }
    edge(painter, width, height, focused);
    if resizable {
        painter.pattern(w - 7, h - GRIP as i32, 6, GRIP, Pattern { rows: &GRIP_MARKS, cols: 6, pitch: (6, GRIP as u8) }, colours.text);
    }
    let x_of = |button| if resizable { resizable_button_x(button, width) } else { button_x(button, width) };
    let buttons: &[(Part, &[u16; 6])] = if resizable {
        &[(Part::Minimize, &MINIMIZE), (Part::Maximize, &MAXIMIZE), (Part::Close, &CLOSE)]
    } else {
        &[(Part::Minimize, &MINIMIZE), (Part::Close, &CLOSE)]
    };
    for &(button, rows) in buttons {
        let (x, y) = (x_of(button) as i32, BUTTON_Y as i32);
        painter.outline(x, y, BUTTON, BUTTON, colours.text);
        painter.pattern(x + 3, y + 3, 6, 6, Pattern { rows, cols: 6, pitch: (6, 6) }, colours.text);
    }
    // The title stops before the buttons.
    let room = (x_of(Part::Minimize).saturating_sub(TEXT_X + BUTTON_GAP) / CELL_W as u32) as usize;
    text(painter, TEXT_X as i32, TEXT_Y as i32, title, room, (colours.text, colours.title));
    Some(())
}

/// Draw a frame's outer edge alone.
pub fn edge(painter: &mut Painter<'_, '_>, width: u32, height: u32, focused: bool) {
    painter.outline(0, 0, width, height, if focused { ACTIVE } else { INACTIVE }.edge);
}

/// Paint `draw` at 100% into a `width` x `height` picture, `pitch` pixels to
/// a row; None if it has no room for that.
#[cfg(test)]
pub fn picture(pixels: &mut [u32], width: u32, height: u32, pitch: u32, draw: impl FnOnce(&mut Painter<'_, '_>) -> Option<()>) -> Option<()> {
    use wolfos_model::{display_viewport::{Area, Viewport}, paint::{self, Glyphs, Map}};
    if pitch < width || pixels.len() < pitch as usize * (height as usize - 1) + width as usize {
        return None;
    }
    let map = Map::new(Viewport::scaled(width.max(640).into(), height.max(480).into(), 100)?, 0, 0);
    let (mut slots, mut samples, mut pool) = (vec![None; paint::SLOTS], vec![0; paint::SAMPLES], vec![0; paint::POOL]);
    let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
    let mut tile = vec![0; (width * height) as usize];
    let mut painter = Painter::new(&mut tile, map, Area { x: 0, y: 0, width, height }, &mut glyphs)?;
    painter.enter(0, 0, width, height);
    draw(&mut painter)?;
    for (to, from) in pixels.chunks_mut(pitch as usize).zip(tile.chunks(width as usize)) {
        to[..width as usize].copy_from_slice(from);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(pixels: &mut [u32], width: u32, height: u32, pitch: u32, title: &[u8], focused: bool) -> Option<()> {
        picture(pixels, width, height, pitch, |p| paint(p, width, height, title, focused, false))
    }

    fn draw_resizable(pixels: &mut [u32], width: u32, height: u32, pitch: u32, title: &[u8], focused: bool) -> Option<()> {
        picture(pixels, width, height, pitch, |p| paint(p, width, height, title, focused, true))
    }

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
            // The inside is opaque and covered by the content.
            assert_eq!(at(&p, 50, 30), INSIDE);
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
        // Controls and what is no text draw as the sign for that, which is
        // no question mark, and nor is a character without a glyph.
        let broken = frame("\u{fffd}".as_bytes(), true);
        assert_eq!((frame(b"\x07", true), frame(&[0xfe], true)), (broken.clone(), broken.clone()));
        let missing = frame("漢".as_bytes(), true);
        assert!(missing != broken && missing != frame(b"?", true) && broken != frame(b"?", true));
        // Letters outside ASCII have their designs.
        assert_ne!(frame("ş".as_bytes(), true), frame("s".as_bytes(), true));
        assert_eq!(frame("Ş".as_bytes(), true), frame("S\u{327}".as_bytes(), true));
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
    fn resizable_frames_have_a_maximise_button_and_a_grip() {
        assert_eq!(outer_resizable(600, 400), (602, 421));
        assert_eq!(inner_resizable(602, 421), (600, 400));
        assert_eq!(inner_resizable(1, 3), (0, 0));
        let close = resizable_button_x(Part::Close, W) as i32;
        let maximize = resizable_button_x(Part::Maximize, W) as i32;
        let minimize = resizable_button_x(Part::Minimize, W) as i32;
        assert_eq!((close - maximize, maximize - minimize), (14, 14));
        let y = BUTTON_Y as i32 + 2;
        assert_eq!(part_resizable(close + 1, y, W, H), Some(Part::Close));
        assert_eq!(part_resizable(maximize + 1, y, W, H), Some(Part::Maximize));
        assert_eq!(part_resizable(minimize + 1, y, W, H), Some(Part::Minimize));
        assert_eq!(part_resizable(minimize - 1, y, W, H), Some(Part::Title));
        // The bottom strip and the right edge resize; the left edge doesn't.
        assert_eq!(part_resizable(3, H as i32 - 1, W, H), Some(Part::Resize));
        assert_eq!(part_resizable(3, (H - GRIP) as i32, W, H), Some(Part::Resize));
        assert_eq!(part_resizable(3, (H - GRIP) as i32 - 1, W, H), Some(Part::Border));
        assert_eq!(part_resizable(W as i32 - 1, TITLE_H as i32 + 2, W, H), Some(Part::Resize));
        assert_eq!(part_resizable(0, TITLE_H as i32 + 2, W, H), Some(Part::Border));
        assert_eq!(part_resizable(W as i32 - 1, 3, W, H), Some(Part::Title));
        assert_eq!(part_resizable(W as i32, 3, W, H), None);
        assert_eq!(part_resizable(3, H as i32, W, H), None);
        // A fixed frame has neither.
        assert_eq!(part(maximize + 1, y, W, H), Some(Part::Minimize));
        assert_eq!(part(3, H as i32 - 1, W, H), Some(Part::Border));
        // Drawn: the maximise box, the grip marks, still opaque.
        let mut p = vec![0u32; (W * H) as usize];
        draw_resizable(&mut p, W, H, W, &[b'W'; 64], true).unwrap();
        let (mx, by) = (maximize as u32, BUTTON_Y);
        assert_eq!(at(&p, mx, by), ACTIVE.text);
        assert_eq!(at(&p, mx + 5, by + 4), ACTIVE.text);
        assert_eq!(at(&p, mx + 5, by + 6), ACTIVE.title);
        assert_eq!(at(&p, W - 3, H - 1), ACTIVE.text);
        assert_eq!(at(&p, W - 3, H - GRIP), ACTIVE.edge);
        assert_eq!(at(&p, 3, H - 2), ACTIVE.edge);
        assert!(p.iter().all(|&px| px >> 24 == 0xff));
        for y in 0..TITLE_H {
            for x in minimize as u32 - BUTTON_GAP..minimize as u32 {
                assert_eq!(at(&p, x, y), if y == 0 { ACTIVE.edge } else { ACTIVE.title }, "{x},{y}");
            }
        }
        // Too narrow for three buttons, or too short for the strip.
        assert_eq!(draw_resizable(&mut p, MIN_RESIZABLE_WIDTH - 1, H, W, b"x", true), None);
        assert_eq!(draw_resizable(&mut p, W, TITLE_H + GRIP - 1, W, b"x", true), None);
        assert!(draw_resizable(&mut p, MIN_RESIZABLE_WIDTH, TITLE_H + GRIP, W, b"x", true).is_some());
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
