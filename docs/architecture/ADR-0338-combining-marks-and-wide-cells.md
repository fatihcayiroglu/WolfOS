# ADR-0338: Combining marks and wide cells

## Context

WolfTerminal kept one Unicode scalar per cell: a combining mark took a
cell of its own (drawn as `?`), and East Asian wide characters took one
cell where every other terminal gives them two, so text after them was
misaligned. WolfEditor counted columns the same way. The cell stays four
bytes (21-bit scalar, colours, three attribute bits), which the boot stack
budget for the desktop grid depends on.

## Decision

- `unicode_width` is one pure module shared by the terminal and
  WolfEditor: width 0 for combining marks (U+0300–036F, U+1AB0–1AFF,
  U+1DC0–1DFF, U+20D0–20FF, U+3099–309A, U+FE20–FE2F), 2 for the blocks
  UAX #11 gives as Wide or Fullwidth (Hangul Jamo initials, CJK, kana,
  Hangul syllables, fullwidth forms, the emoji blocks, planes 2 and 3),
  1 for the rest. Blocks are taken whole.
- A combining mark takes no cell: it joins the character just written
  (also the one under a pending wrap, and the first half of a wide
  character). Where Unicode has a canonical composition the cell becomes
  the precomposed letter (e + U+0301 is é, g + U+0306 is ğ); the table
  covers thirteen marks Latin, Turkish and Greek text use and was taken
  from Unicode NFC. Otherwise the mark is dropped and the base stays.
- A wide character takes its cell and the next, which holds `WIDE_TAIL`
  (U+FFFF; input U+FFFF prints as U+FFFD, so the marker is never text). In
  the last column it has no room: that column is blanked and it wraps.
  Writing over either half blanks the other; after an erase or a
  character insert or delete, any half left alone on the row is blanked.
  The renderer draws the second half blank in the cell's colours; there
  are no CJK glyphs yet, so the first half shows the unknown glyph.
- WolfEditor counts cells with the same widths, moves and deletes a letter
  with its marks together, and ends a row before a wide character that
  would not fit.
- Two existing tests that expected wide characters in one cell now expect
  two, and the `font` command says wide characters take two cells.

## Consequences

- CJK and emoji glyphs (twelve pixels wide) are font work for later; the
  grid is already right for them.
- Marks without a precomposed letter are lost from the display; drawing
  them over their base needs glyph composition in the renderer.
- Evidence is host tests only; nothing here is validated on physical
  hardware.
