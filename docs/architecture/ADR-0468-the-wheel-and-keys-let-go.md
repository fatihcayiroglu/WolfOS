# ADR-0468: The mouse's wheel, and keys let go in another window

## Context

The PS/2 mouse was set up in its three-byte mode, so its wheel did nothing.
And a window that lost the focus while a modifier was down never heard it go
up: after Alt+Shift+Tab, or a click elsewhere with Ctrl held, the window went
on as if the key were still down. Only Alt was let go, and only by Alt-Tab.

## Decision

- **The mouse is asked for its wheel** with the three sample rates every wheel
  mouse knows. One that does not answer to them goes on with three bytes.
- **The window under the pointer** gets the wheel, and the focus stays. In
  WolfFiles and WolfEditor a step is three lines, in WolfSettings one setting.
  A list stops at its ends; the arrow keys go round.
- **Programs** get an event of its own, `WIN_EVENT` kind 8, with signed steps.
  `view` makes the picture larger and smaller with it.
- **A modifier that goes up is told to every window's keymap**, whichever has
  the focus. This replaces what Alt-Tab did for Alt alone.

## Evidence

Host tests: the four-byte packets; Alt+Shift+Tab and a change of window with
Ctrl held, then typing; the wheel in three applications while another has the
focus. In QEMU `scripts/qemu_desktop_pictures_smoke.py` turns the wheel over a
picture and compares the screen with what the keys show.

## Limits

- WolfTerminal keeps no lines that scrolled away, so the wheel does nothing
  there.
- In WolfEditor the cursor goes along; the view has no place of its own.
- One wheel, no tilt, and buttons four and five are not read.
- USB mice are not admitted at normal boot; QEMU's PS/2 mouse only.
