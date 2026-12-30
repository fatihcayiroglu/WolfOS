# ADR-0517: Programs retitle and resize their windows, and read the fonts

## Context

A program's window kept the title and size it was opened with, and a program
that wanted letters other than the terminal's had to bring a font. WolfBridge
(ADR-0518) needs both, and so do WolfOS's own programs.

## Decision

- `WIN_TITLE(handle, title, length)` (93): another title, by the rules of the
  first one.
- `WIN_SIZE(handle, width << 16 | height)` (94): another size, as when the person
  drags the window's corner. It becomes as large as there is room for, is
  cleared, and an `EV_RESIZE` says how large. (Since ADR-0563 it is not cleared: what it
  shows stays until the program draws again, and only what is new is empty.)
- `FONTS(offset, buffer, length)` (95): part of the TrueType collection WolfOS
  starts with, at most 64 KiB at once; all zeros ask for its size. It is the same
  for every program and not secret. A program draws its own letters with it.
- Both window calls take only a window of the program that calls, by its handle
  and generation, as the other window calls do.

## Evidence

- Host tests of the calls: another program's window, an old handle, a size or a
  title that is not allowed, reads past the end of the fonts.
- `make desktop-windows-smoke`: windows change their title and size and show
  letters.

## Limits

- One family with its weights. No program can add a font for others.
- Four windows for all programs together, as before.
