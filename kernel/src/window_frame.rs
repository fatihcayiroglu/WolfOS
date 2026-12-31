//! Window frames for the desktop (ADR-0329): a title bar and a one-pixel
//! border, drawn into their own compositor window that sits right below
//! the application window it frames. Pure: no devices, no allocation.
//!
//! Its corners are round, and the focused one's title stands over a line of
//! the accent that fades out (ADR-0620); in high contrast it is square and
//! plain. Without the fonts text is WolfTerminal's 5x9 glyphs.
//!
//! A resizable frame (ADR-0333) adds a maximise button between minimise
//! and close and a handle in its foot: a press there, or on the right edge,
//! starts a resize.

#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;

#[cfg(not(test))]
use crate::terminal_render;
#[cfg(test)]
#[path = "text_line.rs"]
mod text_line;
#[cfg(not(test))]
use crate::text_line;
use text_line::text;
use terminal_render::CELL_W;
use wolfos_model::icons::Icon;
use wolfos_model::paint::Painter;
use wolfos_model::paint::shape::{POINT, between, clear};
use wolfos_model::theme::{SHADOW, Style};
#[cfg(test)]
use wolfos_model::theme::Theme;
use wolfos_model::typeset::Letters;
use wolfos_model::unicode_text;

/// Height of the title bar, border included.
pub const TITLE_H: u32 = 30;
/// Width of the border on the left, right and bottom.
pub const BORDER: u32 = 1;
/// The narrowest frame: room for the title's first letter and both buttons.
pub const MIN_WIDTH: u32 = BORDER + TEXT_X + CELL_W as u32 + 3 * BUTTON_GAP + 2 * BUTTON + BORDER;
/// Left margin of the title text.
const TEXT_X: u32 = 10;
/// The application's sign, and what it takes of the title.
const ICON: u32 = 16;
const ICON_ROOM: u32 = ICON + 7;
/// The size of the title's letters, in tenths of a unit.
const TITLE_EM: u32 = 130;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Colours {
    edge: u32,
    title: u32,
    text: u32,
}

fn colours(focused: bool, style: Style) -> Colours {
    let t = style.tokens();
    match (focused, style.strong()) {
        (true, false) => Colours { edge: between(t.line, style.accent(), 90), title: t.raised, text: t.ink },
        (false, false) => Colours { edge: t.line, title: t.surface, text: t.soft },
        // In high contrast the focused one is the light one (ADR-0458).
        (true, true) => Colours { edge: t.ink, title: t.ink, text: t.surface },
        (false, true) => Colours { edge: 0xffaa_aaaa, title: t.surface, text: t.ink },
    }
}

/// The ground and the sign of a button the pointer is on (ADR-0504): red
/// where a press closes the window.
fn lit(part: Part, colours: Colours, style: Style) -> (u32, u32) {
    match part {
        _ if style.strong() => (colours.text, colours.title),
        Part::Close => style.tokens().danger,
        _ => (style.accent(), style.on_accent()),
    }
}

/// What a title bar shows beside the title (ADR-0504).
#[derive(Clone, Copy, Debug, Default)]
pub struct Dress {
    /// The application's sign, left of the title where there is room.
    pub icon: Option<Icon>,
    /// The button the pointer is on.
    pub lit: Option<Part>,
    /// The window fills its screen: the maximise button brings it back.
    pub whole: bool,
}

/// Height of a frame's foot, its border included: room for the round corners
/// below the content, and what a resizable one is held by.
pub const GRIP: u32 = 6;

/// No corner of a frame is rounder than this.
#[cfg(any(test, wolfos_desktop))]
const ROUND: u32 = 10;

/// The frame's size around content of `width` x `height`.
pub const fn outer(width: u32, height: u32) -> (u32, u32) {
    (width + 2 * BORDER, height + TITLE_H + GRIP)
}

/// The size of a resizable frame around content of `width` x `height`.
pub const fn outer_resizable(width: u32, height: u32) -> (u32, u32) {
    outer(width, height)
}

/// The content size inside a resizable frame of `width` x `height`.
pub const fn inner_resizable(width: u32, height: u32) -> (u32, u32) {
    (width.saturating_sub(2 * BORDER), height.saturating_sub(TITLE_H + GRIP))
}

/// A frame without its content, each part as its left, top, width and height:
/// the title, both edges and the foot, as high as its corners are round: they
/// reach over the content.
#[cfg(any(test, wolfos_desktop))]
pub fn around(width: u32, height: u32) -> [(u32, u32, u32, u32); 4] {
    let foot = height.saturating_sub(ROUND);
    let sides = foot.saturating_sub(TITLE_H);
    [(0, 0, width, TITLE_H.min(height)), (0, TITLE_H, BORDER, sides), (width.saturating_sub(BORDER), TITLE_H, BORDER, sides), (0, foot, width, height - foot)]
}

/// Where the content sits inside its frame.
pub const OFFSET: (i32, i32) = (BORDER as i32, TITLE_H as i32);

/// Side of the square title-bar buttons, and their gap.
pub const BUTTON: u32 = 22;
const BUTTON_GAP: u32 = 4;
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

/// Where a resizable frame `width` wide has room for its title: after its
/// sign and before its buttons.
pub fn title_room(width: u32) -> (u32, u32) {
    let to = resizable_button_x(Part::Minimize, width) - BUTTON_GAP;
    ((TEXT_X + ICON_ROOM).min(to), to)
}

/// The columns a press on a button may land on, as high as the title bar:
/// the button at the edge has all there is up to it, where a pointer stops
/// at the end of the screen.
fn aimed(part: Part, x: u32, width: u32) -> core::ops::Range<u32> {
    x..if part == Part::Close { width } else { x + BUTTON }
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
        if aimed(button, bx, width).contains(&x) {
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
        if aimed(button, bx, width).contains(&x) {
            return Some(button);
        }
    }
    Some(Part::Title)
}

/// Whether a point in frame coordinates is on the title bar, where a press
/// starts a move.
#[cfg(test)]
pub fn on_title(x: i32, y: i32, width: u32) -> bool {
    part(x, y, width, TITLE_H + GRIP) == Some(Part::Title)
}

/// Write `bytes` in the middle of a line `high` units high at (`x`, `y`), in
/// letters as wide as they are, or without the fonts and in scripts whose
/// letters join, in cells (ADR-0620). How many of `room` units that took.
pub fn words(painter: &mut Painter<'_, '_>, (x, y): (i32, i32), high: u32, room: u32, bytes: &[u8], letters: Letters) -> u32 {
    if let Ok(text) = core::str::from_utf8(bytes)
        && let Some(wide) = painter.label((x, y), high, room, text, letters)
    {
        return wide;
    }
    let down = (high as i32 - terminal_render::GLYPH_ROWS as i32) / 2;
    (text(painter, x, y + down, bytes, room as usize / CELL_W, (letters.colour, 0)) * CELL_W) as u32
}

/// How wide [`words`] draws them, where they have the room.
pub fn words_width(painter: &Painter<'_, '_>, bytes: &[u8], em: u32) -> u32 {
    let text = core::str::from_utf8(bytes).unwrap_or("");
    painter.label_width(text, em).unwrap_or_else(|| (unicode_text::text_width(text) * CELL_W) as u32)
}

/// The title bar's colour, for tests.
#[cfg(test)]
pub fn title_colour(focused: bool) -> u32 {
    colours(focused, Style::default()).title
}

/// Draw what a press on a button does, in the middle of it.
fn sign(painter: &mut Painter<'_, '_>, part: Part, whole: bool, (x, y): (i32, i32), colour: u32) {
    let middle = (BUTTON / 2) as i32 * POINT;
    let (x, y) = (x * POINT + middle, y * POINT + middle);
    const HALF: i32 = 4 * POINT;
    const THICK: u32 = 20;
    match part {
        Part::Close => {
            painter.stroke((x - HALF, y - HALF), (x + HALF, y + HALF), THICK, colour);
            painter.stroke((x - HALF, y + HALF), (x + HALF, y - HALF), THICK, colour);
        }
        Part::Maximize if whole => {
            // Two windows: back to the size before.
            let side = 3 * HALF / 2;
            painter.boxed(((x - HALF, y + HALF - side), (side, side)), POINT, Some(THICK), colour);
            painter.stroke((x + HALF - side, y - HALF), (x + HALF, y - HALF), THICK, colour);
            painter.stroke((x + HALF, y - HALF), (x + HALF, y - HALF + side), THICK, colour);
        }
        Part::Maximize => painter.boxed(((x - HALF, y - HALF), (2 * HALF, 2 * HALF)), 2 * POINT, Some(THICK), colour),
        _ => painter.stroke((x - HALF, y + HALF / 2), (x + HALF, y + HALF / 2), THICK, colour),
    }
}

/// Draw a frame of `width` x `height`, its outer size, in the window the
/// painter is at; a resizable one has a maximise button and a handle. A
/// title too long for the bar is cut. `look` is whether it is focused, and
/// how the desktop is drawn. What its corners leave open is not touched.
/// None, with nothing drawn, if the buttons have no room.
pub fn paint(painter: &mut Painter<'_, '_>, width: u32, height: u32, title: &[u8], look: (bool, Style), (resizable, dress): (bool, Dress)) -> Option<()> {
    let least = if resizable { MIN_RESIZABLE_WIDTH } else { MIN_WIDTH };
    if width < least || height < TITLE_H + GRIP {
        return None;
    }
    let (focused, style) = look;
    let colours = colours(focused, style);
    painter.round(0, 0, width, height, style.corner(), colours.title);
    if height > TITLE_H + GRIP {
        painter.fill(0, TITLE_H as i32, width, height - TITLE_H - GRIP, style.tokens().surface);
    }
    if focused && !style.strong() {
        // Where the title ends, a line that fades out like a track in snow.
        painter.sweep(0, TITLE_H as i32 - 2, width * 3 / 5, 2, (style.accent(), clear(style.accent(), 0)));
    }
    edge(painter, width, height, look);
    if resizable {
        let wide = (width / 6).clamp(16, 48);
        painter.round((width - wide) as i32 / 2, (height - GRIP) as i32 + 2, wide, 2, 1, colours.edge);
    }
    let x_of = |button| if resizable { resizable_button_x(button, width) } else { button_x(button, width) };
    let buttons: &[Part] = if resizable { &[Part::Minimize, Part::Maximize, Part::Close] } else { &[Part::Minimize, Part::Close] };
    for &button in buttons {
        let (x, y) = (x_of(button) as i32, BUTTON_Y as i32);
        let mut ink = colours.text;
        if dress.lit == Some(button) {
            let ground;
            (ground, ink) = lit(button, colours, style);
            painter.round(x, y, BUTTON, BUTTON, style.inner(), ground);
        } else if style.strong() {
            painter.outline(x, y, BUTTON, BUTTON, colours.text);
        }
        sign(painter, button, dress.whole, (x, y), ink);
    }
    let mut from = TEXT_X;
    if let Some(icon) = dress.icon
        && x_of(Part::Minimize) >= TEXT_X + ICON_ROOM + 4 * CELL_W as u32 + BUTTON_GAP
    {
        let bright = if focused && !style.strong() { style.accent() } else { colours.text };
        icon.draw(painter, (TEXT_X as i32, ((TITLE_H - ICON) / 2) as i32), ICON, (colours.text, bright));
        from += ICON_ROOM;
    }
    // The title stops before the buttons.
    let room = x_of(Part::Minimize).saturating_sub(from + BUTTON_GAP);
    words(painter, (from as i32, 0), TITLE_H, room, title, Letters { em: TITLE_EM, colour: colours.text, bold: focused });
    Some(())
}

/// Draw a window's shadow around it, on what is behind, and nothing of it
/// outside of `room`, a left, a top, a right and a foot: neither on the bar
/// at the top, which does not lie under the windows, nor on another screen.
pub fn shadow(painter: &mut Painter<'_, '_>, (x, y, width, height): (i32, i32, u32, u32), room: Option<(i32, i32, i32, i32)>, style: Style) {
    let (reach, down) = SHADOW;
    let more = wolfos_model::theme::SHADOW_REACH;
    let (left, top) = (x - more as i32, y - more as i32);
    let (right, foot) = (left + (width + 2 * more) as i32, top + (height + 2 * more) as i32);
    let (x0, y0, x1, y1) = room.map_or((left, top, right, foot), |room| (left.max(room.0), top.max(room.1), right.min(room.2), foot.min(room.3)));
    painter.enter(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32);
    painter.start_at(left, top);
    painter.shadow(more as i32, more as i32, width, height, style.corner(), (reach, down, style.tokens().shadow));
}

/// Draw the ground of what opens over the windows: a panel or a menu.
pub fn sheet(painter: &mut Painter<'_, '_>, width: u32, height: u32, style: Style) {
    // Nothing of what is under it is seen, or all of that would be painted first.
    painter.round(0, 0, width, height, style.corner(), style.tokens().surface);
    let edge = if style.strong() { style.tokens().line } else { between(style.tokens().line, style.accent(), 60) };
    painter.round_edge(0, 0, width, height, style.corner(), edge);
}

/// Draw a strip of the outline that shows where a window would go.
pub fn strip(painter: &mut Painter<'_, '_>, width: u32, height: u32, style: Style) {
    painter.fill(0, 0, width, height, style.accent());
}

/// Draw what a window on its way is seen as: its colours and its sign, with
/// the ground behind it (ADR-0625).
pub fn card(painter: &mut Painter<'_, '_>, width: u32, height: u32, sign: wolfos_model::icons::Icon, style: Style) {
    let t = style.tokens();
    let radius = style.corner().min(height / 3).min(width / 3);
    painter.round(0, 0, width, height, radius, wolfos_model::paint::shape::clear(t.surface, 0xd8));
    painter.ring(0, 0, width, height, radius, (1, style.accent()));
    let size = (width.min(height) / 3).clamp(12, 72).min(width).min(height);
    sign.draw(painter, ((width - size) as i32 / 2, (height - size) as i32 / 2), size, (t.soft, style.accent()));
}

/// Draw a frame's outer edge alone.
pub fn edge(painter: &mut Painter<'_, '_>, width: u32, height: u32, look: (bool, Style)) {
    painter.round_edge(0, 0, width, height, look.1.corner(), colours(look.0, look.1).edge);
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
        picture(pixels, width, height, pitch, |p| paint(p, width, height, title, (focused, Style::default()), (false, Dress::default())))
    }

    fn draw_resizable(pixels: &mut [u32], width: u32, height: u32, pitch: u32, title: &[u8], focused: bool) -> Option<()> {
        picture(pixels, width, height, pitch, |p| paint(p, width, height, title, (focused, Style::default()), (true, Dress::default())))
    }

    const ACTIVE: fn() -> Colours = || colours(true, Style::default());
    const INACTIVE: fn() -> Colours = || colours(false, Style::default());

    const W: u32 = 140;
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
    fn the_focus_changes_nothing_but_the_parts_around_the_content() {
        for (width, height) in [(W, H), (200, 120), (100, 44)] {
            let look = |focused| {
                let mut p = vec![0; (width * height) as usize];
                picture(&mut p, width, height, width, |painter| {
                    paint(painter, width, height, b"Title", (focused, Style::default()), (true, Dress::default()))?;
                    // The content goes over the frame, and the edge over that.
                    painter.fill(BORDER as i32, TITLE_H as i32, width - 2 * BORDER, height - TITLE_H - GRIP, 0xff12_3456);
                    edge(painter, width, height, (focused, Style::default()));
                    Some(())
                })
                .unwrap();
                p
            };
            let (on, off) = (look(true), look(false));
            for (n, (on, off)) in on.iter().zip(&off).enumerate() {
                let (x, y) = (n as u32 % width, n as u32 / width);
                let within = around(width, height).iter().any(|&(left, top, w, h)| (left..left + w).contains(&x) && (top..top + h).contains(&y));
                assert!(on == off || within, "{x} {y} of {width}x{height}");
            }
            assert_ne!(on, off);
        }
    }

    #[test]
    fn sizes_and_offsets() {
        assert_eq!(outer(600, 400), (602, 436));
        assert_eq!(OFFSET, (1, 30));
        assert!(on_title(0, 0, W));
        assert!(on_title(W as i32 / 2, TITLE_H as i32 - 1, W));
        assert!(!on_title(W as i32 - 1, 0, W));
        assert!(!on_title(W as i32 - 8, 8, W));
        assert!(!on_title(0, TITLE_H as i32, W));
        assert!(!on_title(-1, 3, W));
        assert!(!on_title(W as i32, 3, W));
    }

    #[test]
    fn in_high_contrast_everything_is_far_from_what_is_behind_it() {
        use wolfos_model::ease::contrast;
        for (focused, c) in [true, false].map(|focused| (focused, colours(focused, Style::of(Theme::Strong)))) {
            assert!(contrast(c.text, c.title) >= 70);
            // The desktop behind is black.
            assert!(contrast(c.edge, 0xff00_0000) >= 70);
            let mut p = vec![0; 200 * 60];
            picture(&mut p, 200, 60, 200, |p| paint(p, 200, 60, b"Title", (focused, Style::of(Theme::Strong)), (true, Dress::default()))).unwrap();
            assert_eq!((p[0], p[200 * 2 + 3]), (c.edge, c.title));
            // The content's first pixels stay its own.
            assert_eq!(p[200 * 30 + 1], 0xff00_0000);
        }
    }

    #[test]
    fn the_border_and_bar_take_the_focus_colours() {
        for (focused, c) in [(true, ACTIVE()), (false, INACTIVE())] {
            let p = frame(b"", focused);
            assert_eq!((at(&p, W / 2, 0), at(&p, W / 2, H - 1), at(&p, 0, 30), at(&p, W - 1, 30)), (c.edge, c.edge, c.edge, c.edge));
            assert_eq!((at(&p, W / 2, 3), at(&p, W - 2, TITLE_H - 1), at(&p, W / 2, H - 2)), (c.title, c.title, c.title));
            // What is behind its corners is left alone.
            for (x, y) in [(0, 0), (W - 1, 0), (0, H - 1), (W - 1, H - 1), (1, 1)] {
                assert_eq!(at(&p, x, y), 0);
            }
            // The focused one has the accent under its title.
            assert_eq!(at(&p, 1, TITLE_H - 1) == c.title, !focused);
            // The inside is opaque and covered by the content.
            assert_eq!(at(&p, 50, 30), Style::default().tokens().surface);
            assert!((0..H).all(|y| at(&p, 20, y) >> 24 == 0xff) && (10..H - 10).all(|y| (0..W).all(|x| at(&p, x, y) >> 24 == 0xff)));
        }
        assert_ne!(title_colour(true), title_colour(false));
    }

    #[test]
    fn the_title_is_drawn_in_the_bar_and_cut_to_fit() {
        const TEXT_Y: u32 = (TITLE_H - 9) / 2;
        let p = frame(b"A", true);
        let lit: Vec<(u32, u32)> = (0..TITLE_H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .filter(|&(x, y)| x < button_x(Part::Minimize, W) && at(&p, x, y) == ACTIVE().text)
            .collect();
        assert!(!lit.is_empty());
        assert!(lit.iter().all(|&(x, y)| (TEXT_X..TEXT_X + 5).contains(&x) && (TEXT_Y..TEXT_Y + 9).contains(&y)));
        // A title wider than the bar stops at its edge.
        let long = [b'W'; 64];
        let p = frame(&long, false);
        let last_x = (0..TITLE_H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .filter(|&(x, y)| x < button_x(Part::Minimize, W) && at(&p, x, y) == INACTIVE().text)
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
    fn a_title_bar_shows_whose_it_is_and_what_a_press_would_do() {
        use wolfos_model::ease::contrast;
        let shown = |style: Style, width: u32, dress: Dress| {
            let mut p = vec![0; (width * H) as usize];
            picture(&mut p, width, H, width, |p| paint(p, width, H, b"Title", (true, style), (true, dress))).unwrap();
            p
        };
        let all = |p: &[u32], width: u32, x: u32, wide: u32| -> Vec<u32> {
            (0..TITLE_H).flat_map(|y| p[(y * width + x) as usize..][..wide as usize].to_vec()).collect()
        };
        for style in Theme::ALL.map(Style::of) {
            let plain = shown(style, W, Dress::default());
            let iconed = shown(style, W, Dress { icon: Some(Icon::Files), ..Dress::default() });
            // The title goes on after the sign, with the same letters.
            assert_ne!(all(&plain, W, TEXT_X, 8), all(&iconed, W, TEXT_X, 8));
            let letters = |p: &[u32], x: u32| -> Vec<bool> { all(p, W, x, 18).iter().map(|&px| px == colours(true, style).text).collect() };
            assert!(letters(&plain, TEXT_X).contains(&true) && letters(&plain, TEXT_X) == letters(&iconed, TEXT_X + ICON_ROOM));
            // Without room for it the title comes first.
            let narrow = Dress { icon: Some(Icon::Files), ..Dress::default() };
            assert_eq!(shown(style, 100, narrow), shown(style, 100, Dress::default()));
            let whole = shown(style, W, Dress { whole: true, ..Dress::default() });
            for part in [Part::Close, Part::Maximize, Part::Minimize] {
                let x = resizable_button_x(part, W);
                assert_eq!(all(&whole, W, x, BUTTON) != all(&plain, W, x, BUTTON), part == Part::Maximize);
                let here = shown(style, W, Dress { lit: Some(part), ..Dress::default() });
                let (ground, sign) = lit(part, colours(true, style), style);
                assert!(contrast(ground, sign) >= if style.strong() { 70 } else { 45 }, "{part:?} {style:?}");
                assert_eq!(at(&here, x + 2, BUTTON_Y + 2), ground);
                assert_eq!(all(&here, W, 0, x), all(&plain, W, 0, x), "nothing else changes");
            }
        }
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
        let mut wide = vec![7u32; (150 * H) as usize];
        draw(&mut wide, W, H, 150, b"x", true).unwrap();
        assert_eq!(wide[(150 * 5 + 145) as usize], 7);
    }

    #[test]
    fn presses_find_the_buttons_the_bar_and_the_border() {
        let close = button_x(Part::Close, W) as i32;
        let minimize = button_x(Part::Minimize, W) as i32;
        assert_eq!(close, W as i32 - 1 - 4 - BUTTON as i32);
        assert_eq!(minimize, close - 26);
        assert_eq!(part(close, BUTTON_Y as i32, W, H), Some(Part::Close));
        assert_eq!(part(close + 21, BUTTON_Y as i32 + 21, W, H), Some(Part::Close));
        assert_eq!(part(minimize + 5, 6, W, H), Some(Part::Minimize));
        // The gaps are bar; above, below and right of the buttons are they.
        assert_eq!(part(close - 1, 6, W, H), Some(Part::Title));
        assert_eq!(part(close, BUTTON_Y as i32 - 1, W, H), Some(Part::Close));
        assert_eq!(part(close, (BUTTON_Y + BUTTON) as i32, W, H), Some(Part::Close));
        assert_eq!(part(3, 3, W, H), Some(Part::Title));
        assert_eq!(part(3, TITLE_H as i32, W, H), Some(Part::Border));
        assert_eq!(part(W as i32 - 1, H as i32 - 1, W, H), Some(Part::Border));
        assert_eq!(part(W as i32, 3, W, H), None);
        assert_eq!(part(3, H as i32, W, H), None);
        assert_eq!(part(-1, 3, W, H), None);
    }

    #[test]
    fn resizable_frames_have_a_maximise_button_and_a_grip() {
        assert_eq!(outer_resizable(600, 400), (602, 436));
        assert_eq!(inner_resizable(602, 436), (600, 400));
        assert_eq!(inner_resizable(1, 3), (0, 0));
        let close = resizable_button_x(Part::Close, W) as i32;
        let maximize = resizable_button_x(Part::Maximize, W) as i32;
        let minimize = resizable_button_x(Part::Minimize, W) as i32;
        assert_eq!((close - maximize, maximize - minimize), (26, 26));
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
        assert_eq!(part_resizable(W as i32 - 1, 3, W, H), Some(Part::Close));
        assert_eq!(part_resizable(W as i32, 3, W, H), None);
        assert_eq!(part_resizable(3, H as i32, W, H), None);
        // A fixed frame has neither.
        assert_eq!(part(maximize + 1, y, W, H), Some(Part::Minimize));
        assert_eq!(part(3, H as i32 - 1, W, H), Some(Part::Border));
        // Drawn: the maximise box and the handle, which a fixed one has not.
        let mut p = vec![0u32; (W * H) as usize];
        draw_resizable(&mut p, W, H, W, &[b'W'; 64], true).unwrap();
        let (mx, by) = (maximize as u32, BUTTON_Y);
        assert_eq!((at(&p, mx, by), at(&p, mx + 11, by + 11)), (ACTIVE().title, ACTIVE().title));
        assert!((mx + 4..mx + 9).any(|x| at(&p, x, by + 11) != ACTIVE().title));
        assert_eq!(at(&p, W / 2, H - GRIP + 2), ACTIVE().edge);
        assert_eq!(at(&frame(b"", true), W / 2, H - GRIP + 2), ACTIVE().title);
        for y in 1..TITLE_H - 2 {
            for x in minimize as u32 - BUTTON_GAP..minimize as u32 {
                assert_eq!(at(&p, x, y), ACTIVE().title, "{x},{y}");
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
        // Their marks; boxes around them only in high contrast (ADR-0504).
        assert_eq!(at(&p, close, BUTTON_Y), ACTIVE().title);
        let mut strong = vec![0; (W * H) as usize];
        picture(&mut strong, W, H, W, |p| paint(p, W, H, b"", (true, Style::of(Theme::Strong)), (false, Dress::default()))).unwrap();
        for button in [close, minimize] {
            assert_eq!(at(&strong, button, BUTTON_Y), 0xff00_0000);
        }
        // A cross, and a line in the lower half.
        assert_ne!(at(&p, close + 10, BUTTON_Y + 10), ACTIVE().title);
        assert_eq!(at(&p, close + 11, BUTTON_Y + 7), ACTIVE().title);
        assert_ne!(at(&p, minimize + 10, BUTTON_Y + 13), ACTIVE().title);
        assert_eq!(at(&p, minimize + 10, BUTTON_Y + 7), ACTIVE().title);
        // No title pixel lands on or after the minimise button's gap.
        for y in 1..TITLE_H - 2 {
            for x in minimize - BUTTON_GAP..minimize {
                assert_eq!(at(&p, x, y), ACTIVE().title, "{x},{y}");
            }
        }
    }

    #[test]
    fn a_shadow_stays_in_its_room() {
        const GROUND: u32 = 0xff80_8080;
        let look = |room| {
            let mut p = vec![GROUND; 200 * 120];
            picture(&mut p, 200, 120, 200, |painter| {
                painter.clear(GROUND);
                shadow(painter, (50, 40, 80, 40), room, Style::default());
                Some(())
            })
            .unwrap();
            p
        };
        let (free, kept) = (look(None), look(Some((40, 34, 140, 90))));
        for (n, (&free, &kept)) in free.iter().zip(&kept).enumerate() {
            let inside = (40..140).contains(&(n % 200)) && (34..90).contains(&(n / 200));
            assert_eq!(kept, if inside { free } else { GROUND }, "{n}");
        }
        assert!(free[..34 * 200].iter().any(|&pixel| pixel != GROUND));
        assert_eq!(look(Some((-50, -50, 500, 500))), free);
        assert!(look(Some((150, 100, 90, 60))).iter().all(|&pixel| pixel == GROUND));
    }
}
