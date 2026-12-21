//! How many terminal cells a Unicode scalar takes (ADR-0338): none for a
//! combining mark, which joins the character before it; two for East
//! Asian wide and fullwidth characters and pictographs; one for the rest.
//! Shared by WolfTerminal's grid and WolfEditor's columns, so the two
//! agree on where the cursor is. Pure.
//!
//! The ranges are the blocks whose characters Unicode's East Asian Width
//! property (UAX #11) gives as Wide or Fullwidth, taken whole; a few
//! narrow characters inside them, and wide ones outside, count as their
//! block does.

/// Combining marks: the combining blocks for diacritics, symbols and
/// half marks, and kana's voiced sound marks.
pub const fn is_combining(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff | 0x3099..=0x309a | 0xfe20..=0xfe2f
    )
}

/// Wide and fullwidth characters: Hangul Jamo initials, CJK punctuation,
/// kana, ideographs, Yi, Hangul syllables, compatibility ideographs,
/// vertical and small forms, fullwidth forms, and the emoji blocks.
pub const fn is_wide(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x115f
            | 0x2e80..=0x303e
            | 0x3041..=0x33ff
            | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xa000..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1f64f
            | 0x1f900..=0x1f9ff
            | 0x20000..=0x2fffd
            | 0x30000..=0x3fffd
    )
}

/// Cells `ch` takes: 0, 1 or 2.
pub const fn width(ch: char) -> usize {
    if is_combining(ch) {
        0
    } else if is_wide(ch) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_marks_and_wide_characters() {
        for ch in ['a', 'ş', 'İ', 'Ж', 'Ω', '€', '½', ' ', '~'] {
            assert_eq!(width(ch), 1, "{ch}");
        }
        for ch in ['\u{301}', '\u{308}', '\u{327}', '\u{20d7}', '\u{fe20}', '\u{3099}'] {
            assert_eq!(width(ch), 0, "{ch:?}");
        }
        for ch in ['漢', '字', 'あ', 'カ', '한', '。', 'Ａ', '😀', '🤖', '\u{3000}', '\u{20000}'] {
            assert_eq!(width(ch), 2, "{ch}");
        }
        // Just outside the ranges.
        for ch in ['\u{ff61}', '\u{303f}', '\u{1f650}', '\u{2e7f}'] {
            assert_eq!(width(ch), 1, "{ch:?}");
        }
    }
}
