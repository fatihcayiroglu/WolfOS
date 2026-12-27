# ADR-0455: How the screens stand, and the size of text

## Context

The second screen was always at the right, both screens had one scale, the
bars were on the first, and no screen could stand on its side. Text could
only grow together with everything else. The automatic scale never knew how
large a screen really is.

## Decision

- `model/src/screen_setup.rs` holds what the user chose: each screen's scale
  and turn (0, 90, 180, 270), where the second stands (right, left, above,
  below, or showing the same), which one has the bars, and the text size
  (100, 150, 200 %). It works out the layout and is kept in `settings.conf`.
- WolfSettings has a row for each. In the shell: `screens`, and `scale 2 150`
  for one screen.
- A turn, a place, the primary screen and mirroring go back after 15 seconds
  unless confirmed, like a size. A scale or text size that fits needs no
  answer. A screen too narrow on its side is refused.
- The painter knows nothing of turns: a finished tile is copied to the frame
  by a start and two steps (`Turn::steps`). An unturned screen keeps the plain
  copy.
- A mirror draws the whole canvas again at its own whole percentage, in the
  middle of black, so it is sharp too.
- Text size makes the units of a window's content larger in the painter
  (`Painter::zoom`), so glyphs are drawn at that size, not enlarged. A window
  that would not fit every screen takes the largest size that does.
- A screen's size in millimetres comes from its EDID: in QEMU's adapters from
  the start of the register BAR, else from Limine. Damaged tables and modes of
  clearly another shape than the screen's count as not known.

## Evidence

Host tests cover each place, turn and mirror over thirteen sizes, a zoomed
window against the same scale pixel by pixel, the text sizes from 640x480 to
3840x2160, the stored settings and the way back. On QEMU's two VGA adapters
`qemu_desktop_screens_smoke.py` compares the turned and mirrored pictures
pixel by pixel and sees an unconfirmed arrangement go back.

## Limits

- Tried on QEMU's emulated adapters only. A real card keeps its firmware's
  mode, though its EDID, scale, turn and text size apply.
- The refresh rate can't be chosen: these adapters have none, and WolfOS has
  no display driver that sets one. WolfSettings says so.
- 640x480 on its side is a unit too narrow and refused.
- The bars, the launcher and programs' own pixels keep the interface scale.
