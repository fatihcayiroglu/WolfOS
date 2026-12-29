//! The desktop's taskbar (ADR-0332): a bar along the bottom of the screen
//! with one button per application, which also launches the ones that are
//! closed, and the Wolf button at its right end, which opens the launcher
//! (ADR-0334). Pure: no devices, no allocation.

#[cfg(test)]
#[path = "window_frame.rs"]
pub mod window_frame;

#[cfg(not(test))]
use crate::window_frame;
use window_frame::text;
use wolfos_model::icons::Icon;
use wolfos_model::paint::Painter;
use wolfos_model::theme::Theme;

/// Height of the bar.
pub const HEIGHT: u32 = 20;
/// Width of each application's button, and the space around buttons.
pub const BUTTON_W: u32 = 112;
const GAP: u32 = 4;
const BUTTON_H: u32 = HEIGHT - 2 * 3;
const BUTTON_Y: u32 = 3;
const TEXT_DX: u32 = 18;
/// An application's sign, left of its name.
const ICON_DX: u32 = 5;
const TEXT_Y: u32 = BUTTON_Y + (BUTTON_H - 9) / 2;
/// Characters a button's label can show.
const LABEL: usize = ((BUTTON_W - TEXT_DX - 4) / 6) as usize;

pub const BAR: u32 = 0xff10_141c;
const LIGHT_BAR: u32 = 0xffe9_edf2;
const TOP_EDGE: u32 = 0xff3a_3f4a;
/// The line under what is open, and around what the keyboard is on.
const ACCENT: u32 = 0xff7f_b2f0;
const LIGHT_ACCENT: u32 = 0xff1b_4f8c;
const ICON_Y: i32 = (BUTTON_Y + (BUTTON_H - Icon::SIDE) / 2) as i32;

/// Where an application stands, as its button shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Not running: a press launches it.
    Closed,
    /// Running, its window hidden: a press brings it back.
    Minimized,
    /// Running on another desktop: a press goes there (ADR-0490).
    Away,
    /// Running and shown.
    Open,
    /// Shown and holding the keyboard: a press minimises it.
    Focused,
}

/// A button: its label, where its application stands, and its sign.
pub type Button<'a> = (&'a [u8], State, Icon);

/// How the bar as a whole looks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    /// The launcher is open.
    pub open: bool,
    pub theme: Theme,
    /// The button the keyboard is on, the Wolf button after the last.
    pub chosen: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Colours {
    button: u32,
    text: u32,
}

const fn colours(state: State) -> Colours {
    match state {
        State::Closed => Colours { button: BAR, text: 0xff8e_96a2 },
        State::Minimized | State::Away => Colours { button: 0xff26_2a32, text: 0xffa8_aeb8 },
        State::Open => Colours { button: 0xff3a_3f4a, text: 0xffd8_dce2 },
        State::Focused => Colours { button: 0xff2f_6db5, text: 0xffff_ffff },
    }
}

/// The same on light ground (ADR-0496).
const fn light(state: State) -> Colours {
    let (button, text) = match state {
        State::Closed => (LIGHT_BAR, 0xff5a_6270),
        State::Minimized | State::Away => (0xffdd_e2e9, 0xff4a_525e),
        State::Open => (0xffcb_d3de, 0xff1d_222a),
        State::Focused => (0xff2f_6db5, 0xffff_ffff),
    };
    Colours { button, text }
}

const fn colours_of(state: State, theme: Theme) -> Colours {
    match theme {
        Theme::Dark => colours(state),
        Theme::Light => light(state),
        Theme::Strong => strong(state),
    }
}

/// The same in high contrast (ADR-0458): what is shown is also told by an
/// outline, and the focused one by being the only light one.
const fn strong(state: State) -> Colours {
    let (button, text) = match state {
        State::Closed | State::Minimized | State::Away => (0xff00_0000, 0xffaa_aaaa),
        State::Open => (0xff00_0000, 0xffff_ffff),
        State::Focused => (0xffff_ffff, 0xff00_0000),
    };
    Colours { button, text }
}

/// The bars' ground and the line along them.
pub const fn ground(theme: Theme) -> (u32, u32) {
    match theme {
        Theme::Dark => (BAR, TOP_EDGE),
        Theme::Light => (LIGHT_BAR, 0xffb4_bcc8),
        Theme::Strong => (0xff00_0000, 0xffff_ffff),
    }
}

/// The button colour a state is drawn with, for tests and screen checks.
#[cfg(test)]
pub const fn button_colour(state: State) -> u32 {
    colours(state).button
}

/// The left edge of button `index`.
const fn button_x(index: usize) -> u32 {
    GAP + index as u32 * (BUTTON_W + GAP)
}

/// How many buttons fit on a bar `width` wide, left of the Wolf button.
pub const fn capacity(width: u32) -> usize {
    (start_x(width).saturating_sub(GAP) / (BUTTON_W + GAP)) as usize
}

/// Width of the Wolf button.
pub const START_W: u32 = 52;

/// The Wolf button's left edge on a bar `width` wide.
pub const fn start_x(width: u32) -> u32 {
    width.saturating_sub(GAP + START_W)
}

/// Whether bar coordinates (`x`, `y`) are on the Wolf button.
pub fn on_start(x: i32, y: i32, width: u32) -> bool {
    let x0 = start_x(width) as i32;
    (x0..x0 + START_W as i32).contains(&x) && (0..HEIGHT as i32).contains(&y)
}

/// The button under bar coordinates (`x`, `y`), among `count` buttons.
pub fn button_at(x: i32, y: i32, count: usize) -> Option<usize> {
    if x < 0 || y < 0 || y as u32 >= HEIGHT {
        return None;
    }
    let x = x as u32;
    let index = (x.checked_sub(GAP)? / (BUTTON_W + GAP)) as usize;
    let inside = (button_x(index)..button_x(index) + BUTTON_W).contains(&x);
    (index < count && inside).then_some(index)
}

/// Where button `index` of `count` is on a bar `width` wide, the Wolf button
/// after the last: its left edge and its width.
pub const fn span(index: usize, count: usize, width: u32) -> (u32, u32) {
    if index < count { (button_x(index), BUTTON_W) } else { (start_x(width), START_W) }
}

/// Draw the bar, `width` x `HEIGHT`, in the window the painter is at: one
/// button per application, and the Wolf button, lit while the launcher
/// is open. None, with nothing drawn, if the buttons don't fit. A minimised application's label is shown in
/// brackets, a closed one's button as an outline.
pub fn paint(painter: &mut Painter<'_, '_>, width: u32, buttons: &[Button<'_>], Look { open, theme, chosen }: Look) -> Option<()> {
    if buttons.len() > capacity(width) {
        return None;
    }
    let (bar, line) = ground(theme);
    let contrast = theme == Theme::Strong;
    let colours = |state| colours_of(state, theme);
    let accent = if theme == Theme::Light { LIGHT_ACCENT } else { ACCENT };
    painter.fill(0, 0, width, HEIGHT, bar);
    painter.fill(0, 0, width, 1, line);
    for (index, &(label, state, icon)) in buttons.iter().enumerate() {
        let c = colours(state);
        let look = (c.text, c.button);
        let x = button_x(index) as i32;
        painter.fill(x, BUTTON_Y as i32, BUTTON_W, BUTTON_H, c.button);
        if state == State::Closed && !contrast || state == State::Open && contrast {
            painter.outline(x, BUTTON_Y as i32, BUTTON_W, BUTTON_H, line);
        }
        // A line under what runs; the focused one's is whole.
        if !contrast && matches!(state, State::Open | State::Focused) {
            let inset = if state == State::Open { 40 } else { 0 };
            painter.fill(x + inset, (BUTTON_Y + BUTTON_H) as i32 - 1, BUTTON_W - 2 * inset as u32, 1, accent);
        }
        icon.paint(painter, x + ICON_DX as i32, ICON_Y, c.text);
        let (x, y) = (x + TEXT_DX as i32, TEXT_Y as i32);
        if state == State::Minimized {
            let room = LABEL.saturating_sub(2);
            text(painter, x, y, b"[", 1, look);
            let shown = text(painter, x + 6, y, label, room, look);
            text(painter, x + 6 * (shown as i32 + 1), y, b"]", 1, look);
        } else {
            text(painter, x, y, label, LABEL, look);
        }
    }
    let c = colours(if open { State::Focused } else { State::Open });
    let x = start_x(width) as i32;
    painter.fill(x, BUTTON_Y as i32, START_W, BUTTON_H, c.button);
    Icon::Wolf.paint(painter, x + 6, ICON_Y, c.text);
    text(painter, x + 6 + Icon::SIDE as i32 + 5, TEXT_Y as i32, b"Wolf", 4, (c.text, c.button));
    if contrast {
        painter.outline(x, BUTTON_Y as i32, START_W, BUTTON_H, line);
    }
    if let Some(chosen) = chosen {
        // Around the button, in the bar's own margin.
        let (x, wide) = span(chosen, buttons.len(), width);
        let ring = if contrast { 0xffff_ff00 } else { accent };
        painter.outline(x as i32 - 2, BUTTON_Y as i32 - 2, wide + 4, BUTTON_H + 4, ring);
        painter.outline(x as i32 - 1, BUTTON_Y as i32 - 1, wide + 2, BUTTON_H + 2, ring);
    }
    Some(())
}

/// Draw the status bar's ground, `width` x `height`: the taskbar's mirrored.
pub fn paint_status(painter: &mut Painter<'_, '_>, width: u32, height: u32, theme: Theme) {
    let (bar, line) = ground(theme);
    painter.fill(0, 0, width, height, bar);
    painter.fill(0, height as i32 - 1, width, 1, line);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(pixels: &mut [u32], width: u32, pitch: u32, buttons: &[(&[u8], State)]) -> Option<()> {
        let buttons: Vec<Button<'_>> = buttons.iter().map(|&(label, state)| (label, state, Icon::Program)).collect();
        window_frame::picture(pixels, width, HEIGHT, pitch, |p| paint(p, width, &buttons, Look::default()))
    }

    fn draw_start(pixels: &mut [u32], width: u32, pitch: u32, open: bool) -> Option<()> {
        window_frame::picture(pixels, width, HEIGHT, pitch, |p| paint(p, width, &[], Look { open, ..Look::default() }))
    }

    #[test]
    fn the_wolf_button_sits_at_the_right_end_clear_of_the_others() {
        for width in [640u32, 800] {
            let x0 = start_x(width);
            assert_eq!(x0 + START_W + GAP, width);
            assert!(button_x(capacity(width) - 1) + BUTTON_W + GAP <= x0, "{width}");
            assert!(on_start(x0 as i32, 0, width));
            assert!(on_start((x0 + START_W) as i32 - 1, HEIGHT as i32 - 1, width));
            assert!(!on_start(x0 as i32 - 1, 5, width));
            assert!(!on_start((x0 + START_W) as i32, 5, width));
            assert!(!on_start(x0 as i32 + 5, HEIGHT as i32, width));
            assert!(!on_start(x0 as i32 + 5, -1, width));
            assert_eq!(button_at(x0 as i32 + 5, 5, capacity(width)), None);
        }
        let mut p = vec![0u32; (W * HEIGHT) as usize];
        draw(&mut p, W, W, &[]).unwrap();
        draw_start(&mut p, W, W, false).unwrap();
        let mid = (10 * W + start_x(W) + 2) as usize;
        assert_eq!(p[mid], button_colour(State::Open));
        draw_start(&mut p, W, W, true).unwrap();
        assert_eq!(p[mid], button_colour(State::Focused));
        // "Wolf" is written inside the button.
        let lit = (BUTTON_Y..BUTTON_Y + BUTTON_H)
            .flat_map(|y| (start_x(W)..W).map(move |x| (x, y)))
            .filter(|&(x, y)| p[(y * W + x) as usize] == 0xffff_ffff)
            .count();
        assert!(lit > 20, "{lit}");
        assert_eq!(draw_start(&mut p[..10], W, W, true), None);
        assert_eq!(draw_start(&mut p, W, W - 1, true), None);
    }

    const W: u32 = 640;

    fn bar(buttons: &[(&[u8], State)]) -> Vec<u32> {
        let mut pixels = vec![0u32; (W * HEIGHT) as usize];
        draw(&mut pixels, W, W, buttons).unwrap();
        pixels
    }

    fn at(p: &[u32], x: u32, y: u32) -> u32 {
        p[(y * W + x) as usize]
    }

    #[test]
    fn presses_land_on_buttons_only() {
        assert_eq!(capacity(640), 5);
        assert_eq!(capacity(800), 6);
        assert_eq!(button_at(GAP as i32, 5, 3), Some(0));
        assert_eq!(button_at((GAP + BUTTON_W - 1) as i32, 5, 3), Some(0));
        assert_eq!(button_at((GAP + BUTTON_W) as i32, 5, 3), None);
        assert_eq!(button_at(button_x(2) as i32, 0, 3), Some(2));
        assert_eq!(button_at(button_x(2) as i32, HEIGHT as i32 - 1, 3), Some(2));
        assert_eq!(button_at(button_x(3) as i32, 5, 3), None);
        assert_eq!(button_at(0, 5, 3), None);
        assert_eq!(button_at(10, -1, 3), None);
        assert_eq!(button_at(10, HEIGHT as i32, 3), None);
        assert_eq!(button_at(-3, 5, 3), None);
    }

    #[test]
    fn each_state_has_its_own_look() {
        let buttons: [(&[u8], State); 4] = [
            (b"A", State::Focused),
            (b"B", State::Open),
            (b"C", State::Minimized),
            (b"D", State::Closed),
        ];
        let p = bar(&buttons);
        assert_eq!(at(&p, 0, 0), TOP_EDGE);
        assert_eq!(at(&p, 1, 10), BAR);
        for (index, (_, state)) in buttons.iter().enumerate() {
            // Right of the label, inside the button.
            assert_eq!(at(&p, button_x(index) + 108, 10), button_colour(*state), "{state:?}");
        }
        let distinct: std::collections::HashSet<u32> = buttons.iter().map(|b| button_colour(b.1)).collect();
        assert_eq!(distinct.len(), 4);
        // A closed button has the bar's own colour and an outline.
        assert_eq!(button_colour(State::Closed), BAR);
        assert_eq!(at(&p, button_x(3), 10), TOP_EDGE);
        assert!(p.iter().all(|&px| px >> 24 == 0xff));
    }

    #[test]
    fn labels_are_drawn_and_a_minimised_one_is_bracketed() {
        let open = bar(&[(b"Term", State::Open)]);
        let minimised = bar(&[(b"Term", State::Minimized)]);
        let lit = |p: &[u32], colour: u32| (0..HEIGHT).flat_map(|y| (0..start_x(W)).map(move |x| (x, y))).filter(|&(x, y)| at(p, x, y) == colour).count();
        assert!(lit(&open, colours(State::Open).text) > 10);
        // Brackets add lit pixels the plain label doesn't have.
        assert!(lit(&minimised, colours(State::Minimized).text) > lit(&open, colours(State::Open).text));
        // A long label stays inside its button.
        let long = bar(&[(&[b'W'; 40], State::Focused)]);
        for y in 0..HEIGHT {
            for x in button_x(0) + BUTTON_W..button_x(1) {
                assert_ne!(at(&long, x, y), colours(State::Focused).text, "{x},{y}");
            }
        }
    }

    #[test]
    fn in_high_contrast_states_are_told_by_more_than_a_shade() {
        use wolfos_model::ease::contrast;
        let look = |state| {
            let mut p = vec![0u32; (W * HEIGHT) as usize];
            window_frame::picture(&mut p, W, HEIGHT, W, |p| paint(p, W, &[(b"Term", state, Icon::Terminal)], Look { theme: Theme::Strong, ..Look::default() })).unwrap();
            let (x, y) = (button_x(0), BUTTON_Y);
            (at(&p, x, y), at(&p, x + 1, y + 1))
        };
        assert_eq!(look(State::Closed), (0xff00_0000, 0xff00_0000));
        assert_eq!(look(State::Open), (0xffff_ffff, 0xff00_0000), "an outline");
        assert_eq!(look(State::Focused), (0xffff_ffff, 0xffff_ffff));
        for state in [State::Closed, State::Minimized, State::Open, State::Focused] {
            assert!(contrast(strong(state).text, strong(state).button) >= 70, "{state:?}");
        }
    }

    #[test]
    fn the_button_the_keyboard_is_on_has_a_ring_of_its_own() {
        for theme in Theme::ALL {
            let draw = |chosen| {
                let mut p = vec![0u32; (W * HEIGHT) as usize];
                let buttons: [Button<'_>; 2] = [(b"A", State::Focused, Icon::Files), (b"B", State::Closed, Icon::Editor)];
                window_frame::picture(&mut p, W, HEIGHT, W, |p| paint(p, W, &buttons, Look { theme, chosen, ..Look::default() })).unwrap();
                p
            };
            let plain = draw(None);
            for chosen in 0..3 {
                let ringed = draw(Some(chosen));
                let (from, wide) = span(chosen, 2, W);
                let changed: Vec<u32> = (0..W * HEIGHT).filter(|&i| ringed[i as usize] != plain[i as usize]).map(|i| i % W).collect();
                assert_eq!((changed.iter().min(), changed.iter().max()), (Some(&(from - 2)), Some(&(from + wide + 1))), "{chosen}");
                // Nothing of the button itself changes.
                assert_eq!(at(&ringed, from, BUTTON_Y), at(&plain, from, BUTTON_Y));
            }
        }
    }

    #[test]
    fn names_can_be_read() {
        use wolfos_model::ease::contrast;
        for state in [State::Closed, State::Minimized, State::Open, State::Focused] {
            for theme in Theme::ALL {
                let c = colours_of(state, theme);
                assert!(contrast(c.text, c.button) >= 45, "{state:?} {theme:?}");
            }
        }
    }

    #[test]
    fn too_many_buttons_or_too_little_room_is_refused() {
        let mut p = vec![0u32; (W * HEIGHT) as usize];
        let six: [(&[u8], State); 6] = [(b"x", State::Open); 6];
        assert_eq!(draw(&mut p, W, W, &six), None);
        assert_eq!(draw(&mut p, W, W, &six[..5]), Some(()));
        assert_eq!(draw(&mut p[..10], W, W, &six[..1]), None);
        assert_eq!(draw(&mut p, W, W - 1, &six[..1]), None);
    }
}
