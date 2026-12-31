//! Lines, paragraphs, words and sentences of a text, as `NSString` tells of them (ADR-0584).

use alloc::vec::Vec;
use core::ops::Range;

use crate::letters::{characters, joins};

fn ends_line(unit: u16) -> bool {
    matches!(unit, 0x0a | 0x0d | 0x85 | 0x2028 | 0x2029)
}
fn ends_paragraph(unit: u16) -> bool {
    matches!(unit, 0x0a | 0x0d | 0x2029)
}
/// The lines, or with `whole` the paragraphs, that `range` touches: where the first begins,
/// where the last ends, and where what it says ends.
pub fn lines_of(units: &[u16], range: Range<usize>, whole: bool) -> (usize, usize, usize) {
    let is_end = if whole { ends_paragraph } else { ends_line };
    // A line does not end between the two that end it together.
    let ends_at = |n: usize| n > 0 && is_end(units[n - 1]) && !(units[n - 1] == 0x0d && units.get(n) == Some(&0x0a));
    let from = (0..=range.start).rev().find(|&n| n == 0 || ends_at(n)).unwrap_or(0);
    // The end of what is asked for belongs to the line before it, if that is not empty.
    let first = if range.is_empty() { range.start } else { range.end - 1 };
    let end = (first + 1..=units.len()).find(|&n| ends_at(n)).unwrap_or(units.len());
    let mut says = end;
    if end > from && ends_at(end) {
        says -= if units[..end].ends_with(&[0x0d, 0x0a]) { 2 } else { 1 };
    }
    (from, end, says)
}

/// Its letters, with where each begins and ends.
fn places(units: &[u16]) -> Vec<(usize, usize, char)> {
    characters(units).into_iter().map(|(at, count, ch)| (at, at + count, ch)).collect()
}
fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || joins(ch)
}
/// Letters that are words by themselves, as Chinese is written: no spaces tell its words.
fn is_whole_word(ch: char) -> bool {
    matches!(ch, '\u{3041}'..='\u{3096}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3134f}')
}
/// The words in a text, without what is between them.
pub fn words(units: &[u16]) -> Vec<Range<usize>> {
    let all = places(units);
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut n = 0;
    while n < all.len() {
        let (from, mut end, ch) = all[n];
        n += 1;
        if !is_word(ch) {
            continue;
        }
        while let Some(&(_, next, more)) = all.get(n) {
            let before = all[n - 1].2;
            // Such as in "don't" and in "1.5".
            let is_within = all.get(n + 1).is_some_and(|after| match more {
                '\'' | '\u{2019}' | '\u{b7}' => before.is_alphabetic() && after.2.is_alphabetic(),
                '.' => before.is_alphabetic() && after.2.is_alphabetic() || before.is_numeric() && after.2.is_numeric(),
                ',' => before.is_numeric() && after.2.is_numeric(),
                _ => false,
            });
            let goes_on = if is_whole_word(ch) { joins(more) } else { is_word(more) && !is_whole_word(more) || is_within };
            if !goes_on {
                break;
            }
            end = next;
            n += 1;
        }
        out.push(from..end);
    }
    out
}
/// The sentences, with the spaces after them.
pub fn sentences(units: &[u16]) -> Vec<Range<usize>> {
    let all = places(units);
    let (mut out, mut from) = (Vec::new(), 0);
    let mut n = 0;
    while n < all.len() {
        let ch = all[n].2;
        n += 1;
        let is_end = matches!(ch, '.' | '!' | '?' | '\u{2026}' | '\u{3002}' | '\u{ff01}' | '\u{ff1f}');
        if is_end {
            while all.get(n).is_some_and(|next| matches!(next.2, '.' | '!' | '?' | '"' | '\'' | ')' | ']' | '\u{201d}' | '\u{2019}' | '\u{bb}')) {
                n += 1;
            }
            let after = n;
            while all.get(n).is_some_and(|next| next.2 == ' ' || next.2 == '\u{a0}') {
                n += 1;
            }
            // No sentence begins with a small letter, and none after a dot without a space.
            let is_one = matches!(ch, '\u{3002}' | '\u{ff01}' | '\u{ff1f}') || n > after && all.get(n).is_some_and(|next| !next.2.is_lowercase()) || n == all.len();
            if !is_one {
                continue;
            }
        } else if !u16::try_from(u32::from(ch)).is_ok_and(ends_paragraph) || ch == '\r' && all.get(n).is_some_and(|next| next.2 == '\n') {
            continue;
        }
        let end = all[n - 1].1;
        out.push(from..end);
        from = end;
    }
    if from < units.len() {
        out.push(from..units.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }
    fn parts(text: &str, what: fn(&[u16]) -> Vec<Range<usize>>) -> Vec<String> {
        let units = units(text);
        what(&units).into_iter().map(|range| String::from_utf16(&units[range]).unwrap()).collect()
    }

    #[test]
    fn lines_have_a_begin_and_an_end() {
        let text = units("ab\r\ncd\u{2028}ef\n");
        assert_eq!(lines_of(&text, 0..0, false), (0, 4, 2));
        assert_eq!(lines_of(&text, 1..5, false), (0, 7, 6));
        assert_eq!(lines_of(&text, 4..7, false), (4, 7, 6));
        assert_eq!(lines_of(&text, 5..5, true), (4, 10, 9));
        assert_eq!(lines_of(&text, 3..3, false), (0, 4, 2));
        assert_eq!(lines_of(&text, 10..10, false), (10, 10, 10));
        assert_eq!(lines_of(&units("ab"), 1..2, false), (0, 2, 2));
        assert_eq!(lines_of(&[], 0..0, false), (0, 0, 0));
    }

    #[test]
    fn words_and_sentences_are_told_apart() {
        assert_eq!(parts("Don't pay 1,500.25, e.g. to snake_case!", words), ["Don't", "pay", "1,500.25", "e.g", "to", "snake_case"]);
        assert_eq!(parts("çok güzel 狼群 ok", words), ["çok", "güzel", "狼", "群", "ok"]);
        assert_eq!(parts("He ran 1.5 km. \"Why?\" She asked... twice. End", sentences), ["He ran 1.5 km. ", "\"Why?\" ", "She asked... twice. ", "End"]);
        assert_eq!(parts("one\r\ntwo\n", sentences), ["one\r\n", "two\n"]);
    }
}
