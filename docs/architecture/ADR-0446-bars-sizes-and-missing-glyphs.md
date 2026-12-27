# ADR-0446: Bars from edge to edge, more screen sizes, a missing-glyph sign

## Context

The status bar was a 600 unit black box in the middle of the top edge. Below
100% a line one unit wide could still vanish at the far edge of its window. A
character without a glyph showed as `?`, which is also a character. Ultrawide
and 5K screens could not be chosen while WolfOS runs.

## Decision

- The status bar fills the first screen's top edge in the taskbar's colours,
  32 units tall, its text at a 6 unit margin and without a cursor. The work
  area begins below it as before.
- A line at a window's far edge that falls between pixels takes the last one.
- A character no font has shows as an empty box, and U+FFFD, which stands for
  bytes that are not text, as a crossed box. Neither is any character's shape.
- 1366x768, 1600x900, 3440x1440 and 5120x2880 join the offered sizes. The
  Bochs adapter makes only widths that are multiples of eight, so it is not
  offered 1366x768.

## Evidence

Host tests draw lines at every scale and place at a window's edges. Captures
in QEMU at 640x480 to 7680x4320 and 75% to 400% are checked for a status bar
that reaches both edges and ends on its pixel; twelve sizes, ultrawide
and 5K among them, are set, confirmed and checked while the desktop runs.

## Limits

- 1366x768 was not shown in QEMU: neither its firmware nor its adapter offers
  that size here.
- QEMU evidence only.
