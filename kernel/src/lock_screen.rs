//! What the screens show while a passphrase is asked for (ADR-0524): the
//! time, what is asked, a dot for each letter, and nothing of the desktop.
//! Pure: no devices, no allocation; the desk says what is so.

use wolfos_model::desk_words::own;
use wolfos_model::paint::{Covers, Painter};
use wolfos_model::speech::Language;
use wolfos_model::theme::Theme;
use wolfos_model::vault::{Asking, Purpose, Said, Stage};

use super::taskbar;
use super::terminal_render::{CELL_H, CELL_W, palette};

/// What there is to show besides what is asked.
pub struct Shown<'a> {
    pub asking: &'a Asking,
    /// Seconds until the next try.
    pub pause: u64,
    /// "2026-12-29 14:05", if the time is known.
    pub time: Option<[u8; 16]>,
    pub layout: &'a str,
    pub caps: bool,
    pub language: Language,
    pub theme: Theme,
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
const fn height(zoom: u16) -> i32 {
    (CELL_H * zoom as usize / 100) as i32
}

/// Write `text` in the middle of `room` units from `left`, in as many lines
/// as it takes, and say where the next line would be.
fn write(painter: &mut Painter<'_, '_>, (left, room): (i32, u32), mut y: i32, text: &str, zoom: u16, colours: (u32, u32)) -> i32 {
    let cells = (room as usize * 100 / (CELL_W * usize::from(zoom))).max(1);
    let mut rest = text;
    while !rest.is_empty() {
        let count = rest.chars().count();
        let end = if count <= cells {
            rest.len()
        } else {
            let cut = rest.char_indices().nth(cells).map_or(rest.len(), |(at, _)| at);
            rest[..cut].rfind(' ').filter(|&at| at != 0).unwrap_or(cut)
        };
        let line = &rest[..end];
        let count = line.chars().count();
        painter.start_at(left + (room as i32 - width(count, zoom)) / 2, y);
        painter.zoom(zoom);
        for (n, ch) in line.chars().enumerate() {
            super::desk::paint_char(painter, (n * CELL_W) as i32, ch, colours);
        }
        y += height(zoom) + height(zoom) / 4;
        rest = rest[end..].trim_start();
    }
    painter.zoom(100);
    y
}

/// Draw it in the part of the canvas at (`left`, `top`).
pub fn paint(painter: &mut Painter<'_, '_>, (left, top): (i32, i32), (wide, high): (u32, u32), shown: &Shown<'_>) {
    if painter.covers(left, top, wide, high) == Covers::Nothing {
        return;
    }
    let (ground, line) = taskbar::ground(shown.theme);
    let (plain, white) = (palette(shown.theme)[7], palette(shown.theme)[15]);
    painter.enter(left, top, wide, high);
    let all = (left, wide);
    let large = high >= 320;
    let clock = if large { 600 } else { 200 };
    // The time, the date, the title, the box and what is said below it.
    let needed = height(clock) + 24 + 170 + if shown.person.is_some() { 60 } else { 0 };
    let mut y = top + ((high as i32 - needed) / 2).max(4);
    if let Some(time) = shown.time.as_ref().and_then(|time| core::str::from_utf8(time).ok()) {
        y = write(painter, all, y, &time[11..], clock, (white, ground));
        y = write(painter, all, y, &time[..10], 100, (plain, ground)) + if large { 24 } else { 6 };
    }
    if let Some(person) = shown.person {
        y = write(painter, all, y, person, 200, (taskbar::accent(shown.theme), ground));
    }
    y = write(painter, all, y, own(title(shown.asking), shown.language), 200, (white, ground)) + 4;
    if let Some(key) = shown.asking.key() {
        y = write(painter, (left + 8, wide.saturating_sub(16)), y + 4, key, if large { 200 } else { 100 }, (white, ground)) + 8;
        write(painter, (left + 8, wide.saturating_sub(16)), y, own(hint(shown.asking), shown.language), 100, (plain, ground));
        return;
    }
    // The box, with a dot for each letter as long as they fit.
    const STEP: u32 = 10;
    let (box_w, box_h) = (wide.saturating_sub(16).min(320), 26);
    let x = left + (wide - box_w) as i32 / 2;
    painter.start_at(x, y);
    painter.fill(0, 0, box_w, box_h, palette(shown.theme)[0]);
    painter.outline(0, 0, box_w, box_h, if shown.asking.busy() || shown.pause != 0 { line } else { taskbar::accent(shown.theme) });
    let dots = (shown.asking.count() as u32).min((box_w - 16) / STEP);
    for n in 0..dots {
        painter.fill(8 + (n * STEP) as i32, 10, 6, 6, white);
    }
    y += box_h as i32 + 8;
    let text = (left + 8, wide.saturating_sub(16));
    y = write(painter, text, y, own(hint(shown.asking), shown.language), 100, (plain, ground));
    if shown.person.is_some() && shown.others {
        y = write(painter, text, y, own(OTHERS, shown.language), 100, (plain, ground));
    }
    if shown.pause != 0 {
        let mut digits = *b"000";
        for (digit, place) in digits.iter_mut().zip([100, 10, 1]) {
            *digit = b'0' + (shown.pause.min(999) / place % 10) as u8;
        }
        y = write(painter, text, y, own("Seconds until the next try", shown.language), 100, (plain, ground));
        y = write(painter, text, y, core::str::from_utf8(&digits).unwrap_or(""), 100, (plain, ground));
    }
    y = write(painter, text, y + 4, shown.layout, 100, (line, ground));
    if shown.caps {
        write(painter, text, y, own("Caps Lock is on", shown.language), 100, (white, ground));
    }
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
