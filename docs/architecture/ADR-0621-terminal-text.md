# ADR-0621: The terminal's letters and lines

- Status: accepted
- Date: 2026-12-31

## Context

WolfTerminal, WolfEditor and the text of programs' own windows were drawn from
designs of 5x9 dots. They were hard to read, looked like blocks when enlarged,
and had no weight of their own for bold. A window made narrower cut its lines.

## Decision

- **A font for them.** `boot/wolf-fonts.ttc` has Noto Sans Mono (SIL Open Font
  License) as its last font. `Typesetter::even` draws a letter of it as an
  outline in a cell of any size; the designs stay for lines and blocks, which
  fill their cell, and for a medium without fonts. It never stands in for
  another script.
- **A size of their own.** The cells are 8x16 units. `Terminal text` in
  WolfSettings, `screens type 125`, and Ctrl with plus, minus and 0 in
  WolfTerminal and WolfEditor change only these two; by itself the size goes
  with that of all text. `settings.conf` keeps it as `type=`.
- **Lines are laid out anew.** Each row knows whether its text goes on in the
  next one. Another width lays the grid out again in place, and the kept lines
  by changing only where each begins, so no letter is lost and the cost is a
  pass over at most 4096 lines. Copied text has a new line only where one was
  begun. What a program wrote by placing the cursor has no such rows and is cut
  into rows like any line; it draws itself again when told the new size.

## Consequences

The font adds about 100 KiB to the medium. A line that began in the kept part
and ends in the grid is joined in copied text, but stays broken where it left
the grid until it is wholly kept.
