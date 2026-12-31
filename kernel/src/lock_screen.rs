//! What the screens show while a passphrase is asked for (ADR-0524): the
//! time, what is asked, a dot for each letter, and nothing of the desktop.
//! Pure: no devices, no allocation; the desk says what is so.

use wolfos_model::desk_words::own;
use wolfos_model::paint::{Covers, Painter};
use wolfos_model::speech::Language;
use wolfos_model::theme::Style;
use wolfos_model::vault::{Asking, Purpose, Said, Stage};

use wolfos_model::civil_time::Civil;
use super::terminal_render::{CELL_H, CELL_W};
use super::window_frame::{words, words_width};
use wolfos_model::paint::shape::clear;
use wolfos_model::typeset::Letters;

/// What there is to show besides what is asked.
pub struct Shown<'a> {
    pub asking: &'a Asking,
    /// Seconds until the next try.
    pub pause: u64,
    /// The day, and the time as their clock shows it, if it is known.
    pub time: Option<Civil>,
    pub half: bool,
    pub layout: &'a str,
    pub caps: bool,
    pub language: Language,
    pub style: Style,
    /// Whose passphrase it is, if there are several people, and whether
    /// another one may be chosen (ADR-0531).
    pub person: Option<&'a str>,
    pub others: bool,
}

/// How another person is chosen.
pub const OTHERS: &str = "Up and Down choose who you are";

pub const fn title(asking: &Asking) -> &'static str {
    match (asking.stage(), asking.purpose()) {
        (Stage::New, _) => "Choose a passphrase",
        (Stage::Shown, _) => "Your recovery key",
        (Stage::Again, _) => "The same once more",
        (Stage::Current, Purpose::Unlock) => "Locked",
        (Stage::Current, Purpose::Resume) => "This machine hibernated",
        (Stage::Current, _) => "The passphrase there is now",
    }
}

/// What came of the last try, or what to do.
pub const fn hint(asking: &Asking) -> &'static str {
    if asking.busy() {
        return "One moment";
    }
    match (asking.said(), asking.stage(), asking.purpose()) {
        (Said::Wrong, ..) => "That is not the passphrase",
        (Said::TooShort, ..) => "It takes 8 characters or more",
        (Said::Differs, ..) => "They were not the same. Once more from the beginning",
        (Said::Leaving, ..) => "Esc again starts without it: what was open is lost",
        (Said::Failed(why), ..) => why,
        (Said::Nothing, Stage::Shown, _) => "Write it down and keep it away from this machine: it opens what the passphrase opens, and is not shown again. Enter ends",
        (Said::Nothing, Stage::New, _) => "8 characters or more. If it is forgotten nobody can open what it locks",
        (Said::Nothing, Stage::Again, _) => "Enter keeps it, Esc leaves everything as it was",
        (Said::Nothing, Stage::Current, Purpose::Unlock) if asking.spare() => "Type the passphrase or the recovery key, then Enter",
        (Said::Nothing, Stage::Current, Purpose::Unlock) => "Type the passphrase, then Enter",
        (Said::Nothing, Stage::Current, Purpose::Resume) => "Its passphrase, then Enter, goes on with it. Esc starts without it",
        (Said::Nothing, Stage::Current, _) => "Enter goes on, Esc leaves everything as it was",
    }
}

const fn width(count: usize, zoom: u16) -> i32 {
    (count * CELL_W * zoom as usize / 100) as i32
}
/// A line's height: with the fonts room for the tails of letters like p, y
/// and Ş too, which are drawn no further than that.
const fn height(fonts: bool, zoom: u16) -> i32 {
    (if fonts { 17 } else { CELL_H } * zoom as usize / 100) as i32
}
/// From a line to the next.
const fn step(fonts: bool, zoom: u16) -> i32 {
    let high = height(fonts, zoom);
    if fonts { high + high / 12 + 1 } else { high + high / 4 + 2 }
}

/// Letters for a size in percent of the cells', in tenths of a unit.
const fn em(zoom: u16) -> u32 {
    zoom as u32 * 5 / 4
}

/// Write `text` in the middle of `room` units from `left`, in as many lines
/// as it takes, and say where the next line would be. Nothing is drawn
/// without a colour.
fn write(painter: &mut Painter<'_, '_>, (left, room): (i32, u32), mut y: i32, text: &str, zoom: u16, ink: Option<u32>) -> i32 {
    let fonts = painter.has_fonts();
    let wide = |painter: &Painter<'_, '_>, text: &str| match fonts {
        true => words_width(painter, text.as_bytes(), em(zoom)),
        false => width(text.chars().count(), zoom) as u32,
    };
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len();
        while wide(painter, &rest[..end]) > room {
            // A word less, or a letter less of a word that is too long.
            let less = rest[..end].trim_end().rfind(' ').filter(|&at| at != 0);
            let Some(less) = less.or_else(|| rest[..end].char_indices().next_back().map(|(at, _)| at).filter(|&at| at != 0)) else { break };
            end = less;
        }
        let line = &rest[..end];
        let own = wide(painter, line);
        let x = left + (room as i32 - own as i32) / 2;
        if let Some(ink) = ink {
            if fonts {
                words(painter, (x, y), height(fonts, zoom) as u32, own + 2, line.as_bytes(), Letters { em: em(zoom), colour: ink, bold: zoom == 200 });
            } else {
                painter.start_at(x, y);
                painter.zoom(zoom);
                for (n, ch) in line.chars().enumerate() {
                    super::desk::paint_char(painter, (n * CELL_W) as i32, ch, (ink, 0));
                }
                painter.start_at(0, 0);
                painter.zoom(100);
            }
        }
        y += step(fonts, zoom);
        rest = rest[end..].trim_start();
    }
    y
}

/// Draw it in the part of the canvas at (`left`, `top`), over what is there:
/// the time, and below it a card with what is asked.
pub fn paint(painter: &mut Painter<'_, '_>, (left, top): (i32, i32), (wide, high): (u32, u32), shown: &Shown<'_>) {
    if painter.covers(left, top, wide, high) == Covers::Nothing {
        return;
    }
    painter.enter(left, top, wide, high);
    painter.start_at(0, 0);
    let (style, t) = (shown.style, shown.style.tokens());
    let large = high >= 320;
    let clock = if large { 600 } else { 200 };
    let time = shown.time;
    let above = if time.is_some() { step(painter.has_fonts(), clock) + step(painter.has_fonts(), 100) + if large { 28 } else { 6 } } else { 0 };
    let card = wide.saturating_sub(16).min(440);
    let x = left + (wide - card) as i32 / 2;
    let tall = ask(painter, (x, card), 0, shown, false);
    let mut y = top + ((high as i32 - above - tall) / 2).max(4);
    if let Some(time) = time {
        let ((hour, len), mut day) = (time.clock(shown.half), [0; 10]);
        time.text(&mut day);
        let after = write(painter, (left, wide), y, core::str::from_utf8(&hour[..len]).unwrap_or(""), clock, Some(t.ink));
        write(painter, (left, wide), after, core::str::from_utf8(&day).unwrap_or(""), 100, Some(t.ink));
        y += above;
    }
    // Where it is higher than the screen its beginning is seen.
    let ground = if style.rich() { clear(t.surface, 0xe8) } else { t.surface };
    painter.round(x, y, card, tall as u32, style.corner() * 3 / 2, ground);
    painter.round_edge(x, y, card, tall as u32, style.corner() * 3 / 2, t.line);
    ask(painter, (x, card), y, shown, true);
}

/// The card, from `y` on: where it ends. Only told, if not `draw`.
fn ask(painter: &mut Painter<'_, '_>, (left, wide): (i32, u32), y: i32, shown: &Shown<'_>, draw: bool) -> i32 {
    let (style, t) = (shown.style, shown.style.tokens());
    let ink = |colour: u32| draw.then_some(colour);
    let all = (left + 12, wide - 24);
    let mut y = y + 14;
    if let Some(person) = shown.person {
        y = write(painter, all, y, person, 200, ink(style.accent()));
    }
    y = write(painter, all, y, own(title(shown.asking), shown.language), 200, ink(t.ink)) + 4;
    if let Some(key) = shown.asking.key() {
        y = write(painter, all, y + 4, key, if wide >= 400 { 200 } else { 100 }, ink(t.ink)) + 8;
        return write(painter, all, y, own(hint(shown.asking), shown.language), 100, ink(t.soft)) + 12;
    }
    // The box, with a dot for each letter as long as they fit.
    const STEP: u32 = 12;
    let (box_w, box_h) = (all.1.min(320), 32);
    if draw {
        let x = left + (wide - box_w) as i32 / 2;
        painter.round(x, y, box_w, box_h, style.inner(), t.sunk);
        let edge = if shown.asking.busy() || shown.pause != 0 { t.line } else { style.accent() };
        painter.ring(x, y, box_w, box_h, style.inner(), (if edge == t.line { 1 } else { 2 }, edge));
        let dots = (shown.asking.count() as u32).min((box_w - 20) / STEP);
        for n in 0..dots {
            painter.round(x + 10 + (n * STEP) as i32, y + 12, 8, 8, 4, t.ink);
        }
    }
    y += box_h as i32 + 10;
    y = write(painter, all, y, own(hint(shown.asking), shown.language), 100, ink(t.soft));
    if shown.person.is_some() && shown.others {
        y = write(painter, all, y, own(OTHERS, shown.language), 100, ink(t.soft));
    }
    if shown.pause != 0 {
        let mut digits = *b"000";
        for (digit, place) in digits.iter_mut().zip([100, 10, 1]) {
            *digit = b'0' + (shown.pause.min(999) / place % 10) as u8;
        }
        y = write(painter, all, y, own("Seconds until the next try", shown.language), 100, ink(t.soft));
        y = write(painter, all, y, core::str::from_utf8(&digits).unwrap_or(""), 100, ink(t.ink));
    }
    y = write(painter, all, y + 4, shown.layout, 100, ink(t.soft));
    if shown.caps {
        y = write(painter, all, y, own("Caps Lock is on", shown.language), 100, ink(t.ink));
    }
    y + 10
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolfos_model::argon2id::Cost;
    use wolfos_model::vault::Record;

    #[test]
    fn everything_said_is_said_in_turkish_too() {
        let record = Record { cost: Cost { blocks: 64, passes: 1 }, salt: [1; 16], public: [1; 32], chip: false, spare: false };
        let other = Record { public: [2; 32], ..record };
        let same = |asking: &Asking| {
            for word in [title(asking), hint(asking)] {
                assert!(own(word, Language::Turkish) != word, "{word}");
                assert_eq!(own(word, Language::English), word);
            }
        };
        for (purpose, known) in [(Purpose::Unlock, true), (Purpose::Resume, true), (Purpose::Set(wolfos_model::vault::Part::Nowhere), false), (Purpose::Remove, true)] {
            let mut asking = Asking::new(purpose, known.then_some(record)).unwrap();
            same(&asking);
            asking.escape();
            same(&asking);
            for phrase in ["short", "long enough", "another one", "long enough", "long enough"] {
                asking.write(phrase);
                asking.enter(0);
                same(&asking);
                if asking.busy() {
                    asking.answer(other, 0);
                    same(&asking);
                }
            }
        }
        let mut asking = Asking::new(Purpose::Unlock, Some(Record { spare: true, ..record })).unwrap();
        same(&asking);
        asking = Asking::new(Purpose::Spare, Some(record)).unwrap();
        same(&asking);
        asking.show(&wolfos_model::recovery_key::Spare::new([1; 16]));
        same(&asking);
        for word in [OTHERS, "Seconds until the next try", "Caps Lock is on"] {
            assert!(own(word, Language::Turkish) != word);
        }
    }
}
