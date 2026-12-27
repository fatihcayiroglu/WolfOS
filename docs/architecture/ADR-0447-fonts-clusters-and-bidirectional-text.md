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

## Limits

- No Khmer, Myanmar, Sinhala, Tibetan, Syriac or Mongolian, and only the few
  emoji that Noto Sans Symbols 2 has, in one colour.
