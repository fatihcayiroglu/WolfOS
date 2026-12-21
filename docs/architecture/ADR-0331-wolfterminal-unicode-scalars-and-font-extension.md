# ADR-0331: Preserve Unicode scalars in WolfTerminal and extend the native font

Status: candidate; runtime acceptance pending CI.

## Decision

Keep the terminal's allocation-free, fixed-width grid, but stop narrowing
decoded UTF-8 to ISO-8859-9. Each cell holds one valid Unicode scalar, two
four-bit palette indices, and three attribute bits in a single u32.
This preserves the four-byte cell footprint and avoids enlarging the
normal desktop grid on the 128 KiB guarded boot stack.

Malformed, overlong, surrogate and out-of-range encodings display a
replacement scalar; partial sequences survive input chunk boundaries.
Row operations copy the packed cell as a single unit. A full-region
scroll erases the region without subtracting past its start. Existing
Latin-5 test fixtures use an explicitly lossy projection, not storage.

Glyph selection uses the original ASCII and Turkish bitmaps unchanged, plus
WolfOS-owned original 5x9 designs and shape aliases for basic Greek (including
precomposed modern Greek accents), Russian Cyrillic, selected Ukrainian and
Belarusian letters, Western European Latin letters, and selected symbols.
Missing glyphs render as the existing question mark; their scalars are not
lost. No third-party font, new allocation, or new dependency is required.

The desktop-only `font` command provides a reproducible diagnostic in the
normal runtime. It has no system action, and its output includes examples
of both supported and currently unsupported glyphs.

## Acceptance and limitations

Host tests check scalar preservation, split UTF-8, invalid scalar ranges,
packed colour/attribute round trips, editing and scrolling, glyph coverage
and exact pixels. Existing terminal images and dirty rows remain gated.
The published 40x12 session's golden FNV changes only because its euro
glyph is no longer a question mark. An independent reference rendering
reproduces both fingerprints; 18 changed pixels lie inside row 3,
column 11 (zero-based). A regression test checks all 60 pixels of that
cell and restores the prior placeholder to require the original full-image
FNV. Frame and cell counts are unchanged.
The normal desktop QEMU acceptance step types clear and font via PS/2,
then validates the foreground and background pixels of five sample glyphs
in its final screenshot, in addition to all previous input, focus, drag
and power-off evidence. Negative fixtures reject a corrupted glyph pixel.

This is not complete Unicode text layout: there are no combining clusters,
wide cells, Arabic shaping, bidirectional layout, CJK or emoji bitmaps,
font loading or additional keyboard layouts. All valid scalars occupy one
cell, matching WolfShell's editor; unsupported glyphs are placeholders.
Physical display/input validation is not claimed. Window management, WolfFS,
driver policy and user process execution are not changed.
