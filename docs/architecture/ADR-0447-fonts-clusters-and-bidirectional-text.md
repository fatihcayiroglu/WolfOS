# ADR-0447: Fonts, grapheme clusters and bidirectional text

## Context

WolfOS drew its own Latin, Greek and Cyrillic designs and an empty box for
everything else. A character was a cell and a cell a character.

## Decision

- `model/src/font.rs` reads TrueType and CFF outlines from a font collection
  and fills them with exact coverage. Every offset, count, nesting depth and
  operator is checked; a damaged font has no glyph, not a wrong read.
- `scripts/build_font_resource.py` makes `boot/wolf-fonts.ttc` from 22 Noto
  fonts, 10.1 MB, with only the characters and layout tables in use. The
  notices of all data others made are in `boot/NOTICES.txt`.
- A character goes to WolfOS's own design if it has one, then to the first
  font that has it, then to the missing-glyph sign.
- `model/src/unicode_text.rs` holds the tables for clusters (UAX 29), widths
  (UAX 11), composition and direction, and `bidi.rs` the algorithm (UAX 9).

## Evidence

Unicode's own files pass: 1,187 grapheme breaks, 91,707 bidirectional
character cases and 770,241 class cases. 300 rounds of damaged fonts are read
without a panic or an access out of range.

Every assigned character has a glyph in 57 blocks, and a test asks for each:
Latin with its supplement and Extended-A, B and E, IPA, Greek Extended, Cyrillic,
Armenian, Georgian, Devanagari, Bengali, Gurmukhi, Gujarati, Tamil, Malayalam,
Thai, Ethiopic, kana, Bopomofo, Hangul, the CJK radicals, arrows,
mathematics, Miscellaneous Symbols and others. Damaged fonts are also shaped
and drawn whole: 60 of them, the slowest page in little more than the whole fonts take: a run
has a budget of looks at its tables, and lists longer than any font has are cut.

Partly covered, with glyphs of all assigned: Greek and Coptic 121 of 135 (no
Coptic), Hebrew 87 of 88, Arabic 247 of 248, Arabic Extended-A 74 of 95, Oriya
90 of 91, Telugu 98 of 100, Kannada 89 of 91, Lao 67 of 83, CJK ideographs
20,976 of 20,992 and none of the extensions, compatibility ideographs 366 of
472, Dingbats 180 of 192, pictographs 291 of 768, transport signs 45 of 118.

## Limits

- No Khmer, Myanmar, Sinhala, Tibetan, Syriac or Mongolian, and only the few
  emoji that Noto Sans Symbols 2 has, in one colour.
