# ADR-0432: Interface scale and a larger desktop canvas

## Decision

- The desktop's canvas grows from at most 1280x720 to 1920x1080 logical
  pixels. A terminal's grid may now have 128 rows, which its record of changed
  rows holds in 128 bits.
- The interface scale is chosen while the desktop runs: `scale auto|100|125|
  150|175|200|250|300|400` in WolfTerminal or the last row of WolfSettings. It
  is kept in `settings.conf`. Only scales whose canvas lies between 640x480 and
  1920x1080 on the screen in use are offered; a kept one that no longer fits is
  ignored and stays in the file.
- `auto` is what the desktop did before (ADR-0407), pixel for pixel, so no
  screen changes unless asked. Whole hundreds show each canvas pixel as an exact
  square: 1920x1080 at 100%, 3840x2160 at 200%, 7680x4320 at 400%.
- A change lays the desktop out again in place: windows keep their size and
  corner where they fit, maximised ones fill the new work area, programs are
  told their window's new size, and the pointer stays over the same part of the
  screen. The display's own mode is not touched, so a change cannot leave the
  screen dark and needs no countdown to undo it.
- The image pool's ledger is a static of its own. It was the one field of the
  desktop's buffers that is not zero, and so put all of them into the kernel
  file: its data shrinks from 23 MB to 1.1 MB. The larger canvas costs 45 MB of
  memory at run time.

## Evidence

Host tests change the scale back and forth with windows open, maximised and
owned by programs, and compare the picture with a repaint in full.
`make desktop-session-smoke` boots normal WolfOS on QEMU at 1920x1080 and
3840x2160, types `scale 100`, `200` and `400`, and checks every pixel of the
screen against the canvas.

## Limits

- One screen. Nearest-neighbour scaling, so 125%, 150%, 175% and 250% have
  uneven pixels, as `auto` has on 1920x1080.
- 2560x1440 has no 100%, and nothing draws more than 1920x1080 pixels.
- No physical display was tried.
