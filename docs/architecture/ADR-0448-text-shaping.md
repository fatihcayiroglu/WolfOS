# ADR-0448: Text shaping

## Context

Arabic letters join, Indic syllables reorder and marks stand on their base:
drawing a font's glyphs side by side is wrong for most scripts.

## Decision

`model/src/shape.rs` is WolfOS's own OpenType layout engine: the GSUB and
GPOS lookups the fonts use, with joining for Arabic, syllables and reordering
for the Indic scripts, composition for Hangul and mark placing for all. The
work one line can ask for is bounded, whatever its font says.

## Evidence

2,543 lines in `model/tests/shaping.txt` come out glyph for glyph and unit for
unit as HarfBuzz sets them with the same fonts, in 15 groups of scripts;
so did three more seeds of about 57,000 lines each, which
`scripts/build_shape_vectors.py` makes, with variation selectors, signs that
stand alone, and vowels that must not follow each other: a dotted circle
shows those.

## Limits

- The fonts have no other forms for variation selectors: a character with one
  looks as it does without.
- Fonts other than those WolfOS brings are not compared.
