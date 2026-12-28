# ADR-0445: The desktop drawn at the screen's own resolution

## Context

The desktop was drawn at 100% into one canvas and that picture was enlarged
for the screen, nearest pixel by nearest pixel. Text on a 4K screen had the
detail of a 720p one, 125% and 150% gave strokes of uneven width, and the
canvas and a buffer for every window limited how large a desktop could be. A
screen whose size had no whole scale kept a border.

## Decision

- Layout, hit testing and the pointer stay in logical units. A `Viewport`
  turns units into physical pixels by one rule: a shape begins at the first
  pixel of its first unit and ends where the next one begins, so neighbours
  neither overlap nor leave a gap at any scale. The pointer uses the inverse.
- Nothing but a program's own surface has a buffer. The compositor keeps the
  windows and up to eight changed areas; each is drawn in tiles of at most
  1024x64 pixels, from the topmost window that fills the tile upwards, and
  copied to the screen once.
- Text and signs are patterns of points. At 100% each point is a pixel; at
  other scales the pattern's strokes are drawn as shapes with smooth
  diagonals and whole, even straights, and kept in a bounded cache.
- A line one unit wide is at least one pixel, and a window's edge is drawn
  after its content: at 75% neither may disappear.
- The interface scale is automatic, or 75, 100, 125, 150, 175, 200, 250, 300 or
  400%, per screen in the desktop's state. The canvas always fills the screen.
- The flavors that test the older drawing keep it; it is not in the desktop.
- Large tables (terminal grids, open files) are made in place when the desktop
  starts, not stored in the kernel's file: 10.2 MB became 1.9 MB.

## Evidence

Host tests compare tiles of any size with one large tile at eight scales,
check that text at 100% is what the older drawing gives, and that no line is
lost. In QEMU, captures at 640x480 to 7680x4320 and at each scale are checked
for the background, the taskbar's edges, the terminal's frame on its exact
pixels on every side, and for smooth text at every scale but 100%, which an
enlarged picture would not have.

## Limits

- A program's surface is still drawn at 100% and enlarged (until ADR-0457).
- QEMU evidence only. The scale is chosen from the resolution: no screen's
  physical size is read yet (until ADR-0455).
