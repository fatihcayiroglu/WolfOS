# ADR-0550: Older lines in WolfTerminal

Status: accepted.

## Context

A line that left the top of WolfTerminal was gone (ADR-0328, ADR-0468). The
start of a long answer could not be read any more.

## Decision

- **The desktop's WolfTerminal keeps 4096 lines or 131072 characters**, whichever
  is reached first, in a fixed place in the kernel's memory (584 KiB). The oldest
  make room. Each takes only as many characters as it has. Their colours stay,
  and so do letters of several characters, which have a table of their own.
- **Shift with Page Up and Page Down** goes a screen less a line, **with Home and
  End** to either end, and the wheel three lines a step. A mark at the right edge
  shows where one is.
- **Who reads older lines goes on reading them** while a program writes. What is
  typed leads back to the newest line.
- **`clear` leaves none** (`CSI 3 J`), nor does a reset. Signing out opens the
  terminal anew, and what was there is overwritten, not only hidden.
- Only lines that leave the top of the whole grid are kept, also those a smaller
  window has no room for. Lines that scroll inside a region a program has set
  below the top are not.
- The other windows with a grid keep nothing: they draw their own lists.

## Evidence

- Host tests: colours, wide letters and clusters, writing while one reads,
  a smaller and a larger grid, the oldest lines going, more clusters than the
  table has, the keys, the wheel, and a second person who finds none.
- `make desktop-comfort-smoke`: the first line of a longer output comes back pixel
  for pixel, and after `clear` nothing does.

## Limits

- A line keeps the width it had: one that is too long for a smaller window is cut
  there, not wrapped again.
- No search, and no choosing of text with the mouse in WolfTerminal.
- The lines are only in memory and gone after a restart, unless the machine
  hibernates, whose image is sealed.
