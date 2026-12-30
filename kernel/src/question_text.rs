//! What the window of a program's question says and where its two buttons are
//! (ADR-0536). The window is drawn by `terminal_window`, the rules are in
//! `wolfos_model::questions`.
use wolfos_model::desk_words as words;
use wolfos_model::questions::{Kind, Package, Question};
use wolfos_model::speech::Language;
use wolfos_model::unicode_text::text_width;

pub const COLS: usize = 58;
pub const ROWS: usize = 9;
/// Where the buttons are.
const BUTTONS: usize = 7;
const LEFT: usize = 2;
/// What `granted` may hold: WolfPkg's permission bits.
const MAY: [&str; 4] = ["read your files", "use the network, if you allow it then", "hear the microphone, if you allow it then", "use the camera, if you allow it then"];

/// The two buttons, yes first.
const fn buttons(kind: Kind) -> [&'static str; 2] {
    match kind {
        Kind::Install => ["Install", "Don't install"],
        Kind::Remove => ["Remove", "Keep"],
        _ => ["Allow", "Don't allow"],
    }
}

fn version(packed: u32, out: &mut dyn FnMut(&[u8])) {
    for (n, part) in [packed >> 16, packed >> 8 & 0xff, packed & 0xff].into_iter().enumerate() {
        if n > 0 {
            out(b".");
        }
        number(part, out);
    }
}

fn number(value: u32, out: &mut dyn FnMut(&[u8])) {
    if value >= 10 {
        number(value / 10, out);
    }
    out(&[b'0' + (value % 10) as u8]);
}

/// The question in one line.
fn ask(question: &Question, own: Language, out: &mut dyn FnMut(&[u8])) {
    out(question.program.as_str().as_bytes());
    out(b": ");
    words::say(match question.kind {
        Kind::Network => b"may it use the network?",
        Kind::Serve => b"may other computers call it?",
        Kind::Microphone => b"may it hear the microphone?",
        Kind::Camera => b"may it see through the camera?",
        Kind::Install if question.package.is_some_and(|package| package.was.is_some()) => b"may it upgrade a program?",
        Kind::Install => b"may it install a program?",
        Kind::Remove => b"may it remove a program?",
    }, own, out);
}

/// The lines below it.
fn about(question: &Question, own: Language, line: usize, out: &mut dyn FnMut(&[u8])) {
    let Some(package) = &question.package else {
        let text: &[u8] = match (question.kind, line) {
            (Kind::Network, 0) => b"It can reach any computer until it ends.",
            (Kind::Serve, 0) => b"Computers of your network can reach it until it ends.",
            (Kind::Microphone | Kind::Camera, 0) => b"Until it ends. The status bar shows when it does.",
            (_, 1) => b"Only allow it if you started it for that.",
            _ => b"",
        };
        return words::say(text, own, out);
    };
    match (line, question.kind) {
        (0, _) => told(package, out),
        (1, Kind::Remove) => words::say(b"What it saved stays.", own, out),
        (1, _) => {
            words::say(b"From", own, out);
            out(b" ");
            out(package.publisher.as_str().as_bytes());
            words::say(b", whom you trust.", own, out);
        }
        (2, Kind::Install) if package.granted == 0 => words::say(b"It may use nothing but a folder of its own.", own, out),
        (_, Kind::Install) => {
            let mut granted = MAY.iter().enumerate().filter(|(bit, _)| package.granted & 1 << bit != 0).skip(line - 2);
            if let Some((_, may)) = granted.next() {
                words::say(b"It may", own, out);
                out(b" ");
                words::say(may.as_bytes(), own, out);
                out(b".");
            }
        }
        _ => {}
    }
}

fn told(package: &Package, out: &mut dyn FnMut(&[u8])) {
    out(package.name.as_str().as_bytes());
    out(b" ");
    if let Some(was) = package.was {
        version(was, out);
        out(b" -> ");
    }
    version(package.version, out);
}

/// All of the window, with the button for `yes` or no chosen where the
/// keyboard is on them.
pub fn write(question: &Question, own: Language, chosen: Option<bool>, out: &mut dyn FnMut(&[u8])) {
    out(b"\x1b[?25l\x1b[H\x1b[2J \x1b[1m");
    ask(question, own, out);
    out(b"\x1b[m\r\n");
    for line in 0..BUTTONS - 1 {
        out(b" ");
        about(question, own, line, out);
        out(b"\r\n");
    }
    out(b" ");
    for (n, label) in buttons(question.kind).into_iter().enumerate() {
        let on = chosen == Some(n == 0);
        out(if on { b" \x1b[7m[ " } else { b" [ " });
        words::say(label.as_bytes(), own, out);
        out(if on { b" ]\x1b[m" } else { b" ]" });
    }
    out(b"\r\n  ");
    words::say(match chosen {
        None => b"Super+Y: answer with the keyboard",
        Some(_) => b"Left and Right choose, Enter answers, Escape later",
    }, own, out);
}

/// The same for whom it is read to: the question, what is said about it and
/// the chosen button.
pub fn read(question: &Question, own: Language, yes: bool, out: &mut dyn FnMut(&[u8])) {
    ask(question, own, out);
    for line in 0..BUTTONS - 1 {
        out(b" ");
        about(question, own, line, out);
    }
    out(b" ");
    words::say(buttons(question.kind)[usize::from(!yes)].as_bytes(), own, out);
}

/// The answer a press there gives.
pub fn pressed(question: &Question, own: Language, row: usize, col: usize) -> Option<bool> {
    let mut at = LEFT;
    if row != BUTTONS {
        return None;
    }
    for (n, label) in buttons(question.kind).into_iter().enumerate() {
        let width = 4 + text_width(words::own(label, own));
        if (at..at + width).contains(&col) {
            return Some(n == 0);
        }
        at += width + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolfos_model::questions::Name;
    use std::string::String;
    use std::vec::Vec;

    fn name(text: &str) -> Name {
        Name::new(text.as_bytes()).unwrap()
    }

    fn question(kind: Kind, package: Option<Package>) -> Question {
        Question { number: 1, pid: 7, program: name("store"), kind, name: Name::EMPTY, package }
    }

    fn plot(was: Option<u32>, granted: u32) -> Package {
        Package { name: name("plot"), version: 0x0100_020d, was, publisher: name("ada"), granted, digest: [0; 32] }
    }

    fn lines(question: &Question, own: Language, chosen: Option<bool>) -> Vec<String> {
        let mut bytes = Vec::new();
        write(question, own, chosen, &mut |part| bytes.extend_from_slice(part));
        let mut text = String::from_utf8(bytes).unwrap();
        for code in ["\x1b[?25l", "\x1b[H", "\x1b[2J", "\x1b[1m", "\x1b[m", "\x1b[7m"] {
            text = text.replace(code, "");
        }
        text.split("\r\n").map(|line| line.trim_end().into()).collect()
    }

    #[test]
    fn it_says_who_wants_what() {
        let shown = lines(&question(Kind::Install, Some(plot(Some(0x0001_ff00), 0b11))), Language::English, None);
        assert_eq!(shown, [
            " store: may it upgrade a program?", " plot 1.255.0 -> 256.2.13", " From ada, whom you trust.", " It may read your files.",
            " It may use the network, if you allow it then.", "", "", "  [ Install ] [ Don't install ]", "  Super+Y: answer with the keyboard",
        ]);
        let shown = lines(&question(Kind::Install, Some(plot(None, 0))), Language::English, Some(false));
        assert_eq!(&shown[1..5], [" plot 256.2.13", " From ada, whom you trust.", " It may use nothing but a folder of its own.", ""]);
        let shown = lines(&question(Kind::Remove, Some(plot(None, 0))), Language::English, None);
        assert_eq!((&*shown[0], &*shown[2], &*shown[3]), (" store: may it remove a program?", " What it saved stays.", ""));
    }

    #[test]
    fn every_line_fits_and_is_written_in_both_languages() {
        let mut all: Vec<Question> = [Kind::Network, Kind::Serve, Kind::Microphone, Kind::Camera].into_iter().map(|kind| question(kind, None)).collect();
        for kind in [Kind::Install, Kind::Remove] {
            all.extend([None, Some(0x0001_0000)].into_iter().flat_map(|was| [0, 1, 15].map(|may| question(kind, Some(plot(was, may))))));
        }
        for question in &all {
            for chosen in [None, Some(true), Some(false)] {
                let (english, turkish) = (lines(question, Language::English, chosen), lines(question, Language::Turkish, chosen));
                assert_eq!((english.len(), turkish.len()), (ROWS, ROWS));
                for (a, b) in english.iter().zip(&turkish) {
                    assert!(text_width(a) < COLS && text_width(b) < COLS, "{a:?} {b:?}");
                    assert!(a != b || a.trim().is_empty() || a.contains("plot"), "{a:?} has no translation");
                }
            }
        }
    }

    #[test]
    fn a_press_answers_only_on_a_button() {
        for own in [Language::English, Language::Turkish] {
            for kind in [Kind::Network, Kind::Install, Kind::Remove] {
                let question = question(kind, None);
                let row = lines(&question, own, None)[BUTTONS].clone();
                for (col, _) in row.chars().enumerate() {
                    // The first button's cells, a gap, the second's.
                    let before: String = row.chars().take(col + 1).collect();
                    let expect = match (before.matches('[').count(), before.matches(']').count()) {
                        (0, _) => None,
                        (1, 0) => Some(true),
                        (1, 1) => before.ends_with(']').then_some(true),
                        _ => Some(false),
                    };
                    assert_eq!(pressed(&question, own, BUTTONS, col), expect, "{row:?} at {col}");
                }
                assert_eq!(pressed(&question, own, BUTTONS, row.chars().count()), None);
                assert_eq!(pressed(&question, own, BUTTONS - 1, 4), None);
            }
        }
    }
}
