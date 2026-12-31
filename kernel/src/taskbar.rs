//! The desktop's taskbar (ADR-0332): a bar along the bottom of the screen
//! with one button per application, which also launches the ones that are
//! closed, and the Wolf button at its right end, which opens the launcher
//! (ADR-0334). Pure: no devices, no allocation.

#[cfg(test)]
#[path = "window_frame.rs"]
pub mod window_frame;

#[cfg(not(test))]
use crate::window_frame;
use window_frame::words;
use wolfos_model::icons::Icon;
use wolfos_model::paint::Painter;
use wolfos_model::paint::shape::{between, clear};
use wolfos_model::theme::Style;
#[cfg(test)]
use wolfos_model::theme::Theme;
use wolfos_model::typeset::Letters;

/// Height of the bar: a finger finds its buttons (ADR-0620).
pub const HEIGHT: u32 = 40;
/// Width of each application's button, and the space around buttons.
pub const BUTTON_W: u32 = 110;
/// The same on a bar with room for wider ones.
pub const WIDE_BUTTON_W: u32 = 124;
const WIDE_BAR: u32 = 1000;
const GAP: u32 = 4;
const BUTTON_Y: u32 = 4;
const BUTTON_H: u32 = HEIGHT - 2 * BUTTON_Y;
/// An application's sign, left of its name.
const ICON: u32 = 18;
const ICON_DX: u32 = 8;
const TEXT_DX: u32 = ICON_DX + ICON + 6;
/// The size of names, in tenths of a unit.
const EM: u32 = 122;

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
    pub style: Style,
    /// The button the keyboard is on, the Wolf button after the last.
    pub chosen: Option<usize>,
    /// The button the pointer is on, counted the same way (ADR-0504).
    pub lit: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Colours {
    button: u32,
    text: u32,
}

fn colours(state: State, style: Style) -> Colours {
    let t = style.tokens();
    let (button, text) = match (state, style.strong()) {
        // In high contrast what is shown is told by an outline, and the
        // focused one by being the only light one (ADR-0458).
        (State::Focused, true) => (t.ink, t.surface),
        (State::Open, true) => (t.surface, t.ink),
        (_, true) => (t.surface, t.soft),
        (State::Closed, false) => (t.bar, t.soft),
        (State::Minimized | State::Away, false) => (between(t.bar, t.raised, 90), t.soft),
        (State::Open, false) => (t.raised, t.ink),
        (State::Focused, false) => (style.tinted(t.raised, 70), t.ink),
    };
    Colours { button, text }
}

/// A key's ground and ink on the keyboard on the screen (ADR-0512).
pub fn look(state: State, style: Style) -> (u32, u32) {
    if state == State::Focused {
        return (style.accent(), style.on_accent());
    }
    let c = colours(state, style);
    (c.button, c.text)
}

/// The bars' ground and the line along them.
pub const fn ground(style: Style) -> (u32, u32) {
    let tokens = style.tokens();
    (tokens.bar, tokens.line)
}

/// What stands out on them: a line under what is open, and the launcher's.
pub const fn accent(style: Style) -> u32 {
    style.accent()
}

/// The button colour a state is drawn with, for tests and screen checks.
#[cfg(test)]
pub fn button_colour(state: State) -> u32 {
    colours(state, Style::default()).button
}

/// How wide the buttons of a bar `width` wide are.
pub const fn button_w(width: u32) -> u32 {
    if width >= WIDE_BAR { WIDE_BUTTON_W } else { BUTTON_W }
}

/// The left edge of button `index` of a bar `width` wide.
const fn button_x(index: usize, width: u32) -> u32 {
    GAP + index as u32 * (button_w(width) + GAP)
}

/// How many buttons fit on a bar `width` wide, left of the Wolf button.
pub const fn capacity(width: u32) -> usize {
    (start_x(width).saturating_sub(GAP) / (button_w(width) + GAP)) as usize
}

/// Width of the Wolf button.
pub const START_W: u32 = 62;

/// The Wolf button's left edge on a bar `width` wide.
pub const fn start_x(width: u32) -> u32 {
    width.saturating_sub(GAP + START_W)
}

/// Whether bar coordinates (`x`, `y`) are on the Wolf button.
pub fn on_start(x: i32, y: i32, width: u32) -> bool {
    let x0 = start_x(width) as i32;
    (x0..x0 + START_W as i32).contains(&x) && (0..HEIGHT as i32).contains(&y)
}

/// The button under bar coordinates (`x`, `y`), among `count` buttons of a bar
/// `width` wide.
pub fn button_at(x: i32, y: i32, count: usize, width: u32) -> Option<usize> {
    if x < 0 || y < 0 || y as u32 >= HEIGHT {
        return None;
    }
    let x = x as u32;
    let index = (x.checked_sub(GAP)? / (button_w(width) + GAP)) as usize;
    let inside = (button_x(index, width)..button_x(index, width) + button_w(width)).contains(&x);
    (index < count && inside).then_some(index)
}

/// Where button `index` of `count` is on a bar `width` wide, the Wolf button
/// after the last: its left edge and its width.
pub const fn span(index: usize, count: usize, width: u32) -> (u32, u32) {
    if index < count { (button_x(index, width), button_w(width)) } else { (start_x(width), START_W) }
}

/// Draw the bar, `width` x `HEIGHT`, in the window the painter is at: one
/// button per application, and the Wolf button, lit while the launcher
/// is open. None, with nothing drawn, if the buttons don't fit. A mark under
/// a name tells how the application stands: wide for the focused one, short
/// for one that is shown, a dot for one that is not, none for a closed one.
pub fn paint(painter: &mut Painter<'_, '_>, width: u32, buttons: &[Button<'_>], Look { open, style, chosen, lit }: Look) -> Option<()> {
    if buttons.len() > capacity(width) {
        return None;
    }
    let (_, line) = ground(style);
    let (y, radius) = (BUTTON_Y as i32, style.inner());
    let (accent, wide) = (accent(style), button_w(width));
    painter.round(0, 0, width, HEIGHT, 0, style.glass());
    painter.fill(0, 0, width, 1, line);
    for (index, &(label, state, icon)) in buttons.iter().enumerate() {
        let c = colours(state, style);
        let x = button_x(index, width) as i32;
        if state != State::Closed {
            painter.round(x, y, wide, BUTTON_H, radius, c.button);
        }
        if state == State::Open && style.strong() {
            painter.outline(x, y, wide, BUTTON_H, line);
        }
        let mark = match state {
            State::Focused => 28,
            State::Open => 12,
            State::Minimized | State::Away => 3,
            State::Closed => 0,
        };
        if mark != 0 {
            let colour = match state {
                _ if style.strong() => c.text,
                State::Focused => accent,
                _ => between(c.button, accent, 170),
            };
            painter.round(x + (wide - mark) as i32 / 2, y + BUTTON_H as i32 - 4, mark, 3, 1, colour);
        }
        let bright = if style.strong() { c.text } else { accent };
        icon.draw(painter, (x + ICON_DX as i32, y + ((BUTTON_H - ICON) / 2) as i32 - 1), ICON, (c.text, bright));
        let letters = Letters { em: EM, colour: c.text, bold: state == State::Focused };
        words(painter, (x + TEXT_DX as i32, y - 1), BUTTON_H, wide - TEXT_DX - 4, label, letters);
    }
    let x = start_x(width) as i32;
    let c = if open { Colours { button: accent, text: style.on_accent() } } else { colours(State::Open, style) };
    painter.round(x, y, START_W, BUTTON_H, radius, c.button);
    let bright = if open || style.strong() { c.text } else { accent };
    Icon::Wolf.draw(painter, (x + 8, y + ((BUTTON_H - ICON) / 2) as i32), ICON, (bright, c.text));
    words(painter, (x + 31, y), BUTTON_H, START_W - 33, b"Wolf", Letters { em: EM, colour: c.text, bold: false });
    if style.strong() {
        painter.outline(x, y, START_W, BUTTON_H, line);
    }
    if let Some(lit) = lit {
        let (x, wide) = span(lit, buttons.len(), width);
        painter.round_edge(x as i32, y, wide, BUTTON_H, radius, accent);
    }
    if let Some(chosen) = chosen {
        // Around the button, in the bar's own margin.
        let (x, wide) = span(chosen, buttons.len(), width);
        painter.ring(x as i32 - 2, y - 2, wide + 4, BUTTON_H + 4, if radius == 0 { 0 } else { radius + 2 }, (2, accent));
    }
    Some(())
}

/// Draw the status bar's ground, `width` x `height`: the taskbar's mirrored.
pub fn paint_status(painter: &mut Painter<'_, '_>, width: u32, height: u32, style: Style) {
    painter.round(0, 0, width, height, 0, style.glass());
    painter.fill(0, height as i32 - 1, width, 1, ground(style).1);
}

/// What the signs at the right end of the status bar tell (ADR-0499).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signs {
    /// Notices not looked at yet.
    pub notices: usize,
    /// They are kept without being shown.
    pub quiet: bool,
    /// Whether the network is there, if the machine has one.
    pub network: Option<bool>,
    /// Whether sound is heard, if the machine has a device for it.
    pub sound: Option<bool>,
    /// The battery's share in percent, and whether it is being charged.
    pub battery: Option<(u8, bool)>,
}

/// From the bar's right end to the signs.
pub const SIGNS_END: i32 = 10;

/// Whether `x` of a bar `width` wide is on the signs or beside them.
pub fn on_signs(x: i32, width: u32, signs: Signs) -> bool {
    (width as i32 - signs_width(signs)..width as i32).contains(&x)
}

/// How far they reach from the bar's right end.
pub const fn signs_width(signs: Signs) -> i32 {
    let count = 1 + signs.network.is_some() as i32 + signs.sound.is_some() as i32;
    SIGNS_END + SIGN_STEP * count + if signs.battery.is_some() { 31 } else { 0 } + if signs.notices > 0 { 26 } else { 0 }
}

/// The side of a sign, and from one to the next.
pub const SIGN: u32 = 14;
const SIGN_STEP: i32 = 21;
/// A battery's sign: this wide with its end.
const BATTERY_W: u32 = 24;
/// How large the count of the notices is written, in tenths of a unit.
const COUNT_EM: u32 = 110;

/// Draw them, from the right end at `right`, their upper row at `y`. A sign
/// stands only for what the machine has.
pub fn paint_signs(painter: &mut Painter<'_, '_>, (right, y): (i32, i32), signs: Signs, style: Style) {
    let t = style.tokens();
    let (plain, dim) = (t.ink, if style.strong() { t.soft } else { between(t.bar, t.soft, 170) });
    let accent = accent(style);
    let mut x = right;
    if let Some((percent, charging)) = signs.battery {
        x -= BATTERY_W as i32;
        painter.round_edge(x, y + 2, BATTERY_W - 3, SIGN - 4, style.inner().min(3), plain);
        painter.fill(x + BATTERY_W as i32 - 2, y + 5, 2, SIGN - 10, plain);
        let full = BATTERY_W - 7;
        // Something is seen until it is empty.
        let filled = (u32::from(percent.min(100)) * full).div_ceil(100);
        let colour = match (style.strong(), charging) {
            (false, true) => accent,
            (false, false) if percent <= 15 => t.danger.0,
            _ => plain,
        };
        painter.fill(x + 2, y + 4, filled, SIGN - 8, colour);
        x -= SIGN_STEP - SIGN as i32;
    }
    for (on, signs) in [(signs.sound, [Icon::Silent, Icon::Sound]), (signs.network, [Icon::Offline, Icon::Network])] {
        if let Some(on) = on {
            x -= SIGN as i32;
            let colour = if on { plain } else { dim };
            signs[usize::from(on)].draw(painter, (x, y), SIGN, (colour, colour));
            x -= SIGN_STEP - SIGN as i32;
        }
    }
    let telling = signs.notices > 0 && !signs.quiet;
    if signs.notices > 0 {
        let count = [b'0' + (signs.notices.min(99) / 10) as u8, b'0' + (signs.notices.min(99) % 10) as u8];
        let count = &count[usize::from(signs.notices < 10)..];
        // In a pill of its own beside the bell.
        let wide = window_frame::words_width(painter, count, COUNT_EM);
        x -= wide as i32 + 8;
        let (ground, ink) = if telling { (accent, style.on_accent()) } else { (t.raised, t.ink) };
        painter.round(x, y, wide + 8, SIGN, if style.strong() { 0 } else { SIGN / 2 }, ground);
        words(painter, (x + 4, y), SIGN, wide + 1, count, Letters { em: COUNT_EM, colour: ink, bold: false });
        x -= 3;
    }
    x -= SIGN as i32;
    let colour = if telling { accent } else { dim };
    Icon::Bell.draw(painter, (x, y), SIGN, (colour, clear(colour, 0xff)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_the_pointer_is_on_has_an_edge() {
        let buttons = [(b"One".as_slice(), State::Closed, Icon::Files), (b"Two", State::Focused, Icon::Editor)];
        for style in Theme::ALL.map(Style::of) {
            let shown = |lit| {
                let mut p = vec![0u32; (400 * HEIGHT) as usize];
                window_frame::picture(&mut p, 400, HEIGHT, 400, |p| paint(p, 400, &buttons, Look { style, lit, ..Look::default() })).unwrap();
                p
            };
            let plain = shown(None);
            for n in 0..3 {
                let (x, wide) = span(n, 2, 400);
                let here = shown(Some(n));
                for (at, (a, b)) in here.iter().zip(&plain).enumerate() {
                    let (px, py) = (at as u32 % 400, at as u32 / 400);
                    // Its corners are round.
                    let corner = !(x + 6..x + wide - 6).contains(&px) && !(BUTTON_Y + 6..BUTTON_Y + BUTTON_H - 6).contains(&py);
                    let inner = !corner && (x + 1..x + wide - 1).contains(&px) && (BUTTON_Y + 1..BUTTON_Y + BUTTON_H - 1).contains(&py);
                    let on = (x..x + wide).contains(&px) && (BUTTON_Y..BUTTON_Y + BUTTON_H).contains(&py);
                    assert!(a == b || on && !inner, "{px} {py}");
                }
                assert_ne!(here, plain);
            }
        }
    }

    #[test]
    fn a_sign_stands_for_what_there_is() {
        let shown = |signs: Signs, style: Style| {
            let mut pixels = vec![0u32; 180 * 28];
            window_frame::picture(&mut pixels, 180, 28, 180, |p| {
                p.fill(0, 0, 180, 28, ground(style).0);
                paint_signs(p, (180 - SIGNS_END, 7), signs, style);
                Some(())
            }).unwrap();
            let lit = |x: usize| (0..28).any(|y| pixels[y * 180 + x] != ground(style).0);
            assert!(!lit(0) && !lit(180 - SIGNS_END as usize), "within its room");
            // Its columns, from the leftmost lit one on.
            (180 - (0..180).find(|&x| lit(x)).unwrap() as i32, pixels)
        };
        for style in Theme::ALL.map(Style::of) {
            let bell = shown(Signs::default(), style);
            assert!((SIGNS_END + 8..=SIGNS_END + SIGN as i32).contains(&bell.0), "{}", bell.0);
            let two = shown(Signs { network: Some(true), sound: Some(false), ..Signs::default() }, style);
            assert_eq!(two.0, bell.0 + 2 * SIGN_STEP);
            let all = Signs { notices: 12, quiet: false, network: Some(true), sound: Some(true), battery: Some((50, false)) };
            let whole = shown(all, style);
            // None is outside of where a press on them counts.
            assert!(on_signs(180 - whole.0, 180, all) && whole.0 + SIGN_STEP > signs_width(all));
            assert!(!on_signs(180 - signs_width(all) - 1, 180, all) && !on_signs(180, 180, all));
            let others = [Signs { network: Some(false), ..all }, Signs { sound: Some(false), ..all }, Signs { battery: Some((10, false)), ..all }, Signs { notices: 13, ..all }, Signs { quiet: true, ..all }];
            assert!(others.into_iter().all(|other| shown(other, style).1 != whole.1));
        }
    }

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
            assert!(button_x(capacity(width) - 1, width) + button_w(width) + GAP <= x0, "{width}");
            assert!(on_start(x0 as i32, 0, width));
            assert!(on_start((x0 + START_W) as i32 - 1, HEIGHT as i32 - 1, width));
            assert!(!on_start(x0 as i32 - 1, 5, width));
            assert!(!on_start((x0 + START_W) as i32, 5, width));
            assert!(!on_start(x0 as i32 + 5, HEIGHT as i32, width));
            assert!(!on_start(x0 as i32 + 5, -1, width));
            assert_eq!(button_at(x0 as i32 + 5, 5, capacity(width), width), None);
        }
        let mut p = vec![0u32; (W * HEIGHT) as usize];
        draw(&mut p, W, W, &[]).unwrap();
        draw_start(&mut p, W, W, false).unwrap();
        let mid = ((BUTTON_Y + BUTTON_H / 2) * W + start_x(W) + 2) as usize;
        assert_eq!(p[mid], button_colour(State::Open));
        draw_start(&mut p, W, W, true).unwrap();
        assert_eq!(p[mid], accent(Style::default()));
        // "Wolf" is written inside the button.
        let lit = (BUTTON_Y..BUTTON_Y + BUTTON_H)
            .flat_map(|y| (start_x(W)..W).map(move |x| (x, y)))
            .filter(|&(x, y)| p[(y * W + x) as usize] == Style::default().on_accent())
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
        // Wider ones where there is room, and as many programs' as before.
        assert_eq!((button_w(999), button_w(1000)), (BUTTON_W, WIDE_BUTTON_W));
        assert!(capacity(1000) >= 7);
        assert_eq!(button_at(GAP as i32, 5, 3, W), Some(0));
        assert_eq!(button_at((GAP + BUTTON_W - 1) as i32, 5, 3, W), Some(0));
        assert_eq!(button_at((GAP + BUTTON_W) as i32, 5, 3, W), None);
        assert_eq!(button_at(button_x(2, W) as i32, 0, 3, W), Some(2));
        assert_eq!(button_at(button_x(2, W) as i32, HEIGHT as i32 - 1, 3, W), Some(2));
        assert_eq!(button_at(button_x(3, W) as i32, 5, 3, W), None);
        assert_eq!(button_at(0, 5, 3, W), None);
        assert_eq!(button_at(10, -1, 3, W), None);
        assert_eq!(button_at(10, HEIGHT as i32, 3, W), None);
        assert_eq!(button_at(-3, 5, 3, W), None);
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
        let (bar, line) = (seen_through(Style::default()), ground(Style::default()).1);
        assert_eq!(at(&p, 0, 0), line);
        assert_eq!(at(&p, 1, 10), bar);
        for (index, (_, state)) in buttons.iter().enumerate() {
            // Right of the label, inside the button.
            let ground = if *state == State::Closed { bar } else { button_colour(*state) };
            assert_eq!(at(&p, button_x(index, W) + 106, 10), ground, "{state:?}");
        }
        let distinct: std::collections::HashSet<u32> = buttons.iter().map(|b| button_colour(b.1)).collect();
        assert_eq!(distinct.len(), 4);
        // A closed one is not drawn but for its sign and its name.
        assert_eq!(at(&p, button_x(3, W), 10), bar);
        assert!(p.iter().all(|&px| px >> 24 == 0xff));
    }

    /// The bar over nothing.
    fn seen_through(style: Style) -> u32 {
        {
            let mut p = [0; 4];
            window_frame::picture(&mut p, 2, 2, 2, |p| { p.round(0, 0, 2, 2, 0, style.glass()); Some(()) }).unwrap();
            p[0]
        }
    }

    #[test]
    fn labels_are_drawn_and_a_mark_tells_how_each_stands() {
        let open = bar(&[(b"Term", State::Open)]);
        let minimised = bar(&[(b"Term", State::Minimized)]);
        let lit = |p: &[u32], colour: u32| (0..HEIGHT).flat_map(|y| (0..start_x(W)).map(move |x| (x, y))).filter(|&(x, y)| at(p, x, y) == colour).count();
        assert!(lit(&open, colours(State::Open, Style::default()).text) > 10);
        assert!(lit(&minimised, colours(State::Minimized, Style::default()).text) > 10);
        // The marks, in high contrast too.
        for style in Theme::ALL.map(Style::of) {
            let marks = [State::Closed, State::Minimized, State::Open, State::Focused].map(|state| {
                let mut p = vec![0u32; (W * HEIGHT) as usize];
                window_frame::picture(&mut p, W, HEIGHT, W, |p| paint(p, W, &[(b"", state, Icon::Terminal)], Look { style, ..Look::default() })).unwrap();
                let y = BUTTON_Y + BUTTON_H - 3;
                let own = if state == State::Closed { at(&p, 1, 10) } else { colours(state, style).button };
                (button_x(0, W) + 30..button_x(0, W) + 90).filter(|&x| at(&p, x, y) != own).count()
            });
            assert!(marks[0] == 0 && marks.is_sorted() && marks[1] >= 1 && marks[2] > marks[1] && marks[3] > marks[2], "{marks:?}");
        }
        // A long label stays inside its button.
        let long = bar(&[(&[b'W'; 40], State::Focused)]);
        for y in 0..HEIGHT {
            for x in button_x(0, W) + BUTTON_W..button_x(1, W) {
                assert_ne!(at(&long, x, y), colours(State::Focused, Style::default()).text, "{x},{y}");
            }
        }
    }

    #[test]
    fn in_high_contrast_states_are_told_by_more_than_a_shade() {
        use wolfos_model::ease::contrast;
        let look = |state| {
            let mut p = vec![0u32; (W * HEIGHT) as usize];
            window_frame::picture(&mut p, W, HEIGHT, W, |p| paint(p, W, &[(b"Term", state, Icon::Terminal)], Look { style: Style::of(Theme::Strong), ..Look::default() })).unwrap();
            let (x, y) = (button_x(0, W), BUTTON_Y);
            (at(&p, x, y), at(&p, x + 3, y + 3))
        };
        assert_eq!(look(State::Closed), (0xff00_0000, 0xff00_0000));
        assert_eq!(look(State::Open), (0xffff_ffff, 0xff00_0000), "an outline");
        assert_eq!(look(State::Focused), (0xffff_ffff, 0xffff_ffff));
        for state in [State::Closed, State::Minimized, State::Open, State::Focused] {
            assert!(contrast(colours(state, Style::of(Theme::Strong)).text, colours(state, Style::of(Theme::Strong)).button) >= 70, "{state:?}");
        }
    }

    #[test]
    fn the_button_the_keyboard_is_on_has_a_ring_of_its_own() {
        for style in Theme::ALL.map(Style::of) {
            let draw = |chosen| {
                let mut p = vec![0u32; (W * HEIGHT) as usize];
                let buttons: [Button<'_>; 2] = [(b"A", State::Focused, Icon::Files), (b"B", State::Closed, Icon::Editor)];
                window_frame::picture(&mut p, W, HEIGHT, W, |p| paint(p, W, &buttons, Look { style, chosen, ..Look::default() })).unwrap();
                p
            };
            let plain = draw(None);
            for chosen in 0..3 {
                let ringed = draw(Some(chosen));
                let (from, wide) = span(chosen, 2, W);
                let changed: Vec<u32> = (0..W * HEIGHT).filter(|&i| ringed[i as usize] != plain[i as usize]).map(|i| i % W).collect();
                assert_eq!((changed.iter().min(), changed.iter().max()), (Some(&(from - 2)), Some(&(from + wide + 1))), "{chosen}");
                // Nothing of the button itself changes.
                assert_eq!(at(&ringed, from + 8, BUTTON_Y), at(&plain, from + 8, BUTTON_Y));
            }
        }
    }

    #[test]
    fn names_can_be_read() {
        use wolfos_model::ease::contrast;
        for state in [State::Closed, State::Minimized, State::Open, State::Focused] {
            for style in Theme::ALL.map(Style::of) {
                let c = colours(state, style);
                assert!(contrast(c.text, c.button) >= 45, "{state:?} {style:?}");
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
