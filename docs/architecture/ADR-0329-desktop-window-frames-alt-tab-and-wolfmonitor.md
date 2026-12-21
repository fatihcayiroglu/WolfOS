# ADR-0329: Desktop window frames, title-bar moves, Alt-Tab and WolfMonitor

## Context

ADR-0328 made the normal boot end in the desktop: a status bar and one
WolfTerminal window. A window could be moved only with Left GUI held,
nothing on screen showed which window had the keyboard, and there was no
way to change focus from the keyboard. With a single application window
there was little to manage.

## Decision

- Every application window has a frame (`window_frame`): a 16-pixel title
  bar with the window's name and a one-pixel border, drawn into its own
  opaque compositor window placed right below the content. The focused
  application's frame is drawn in the active colours, the others in the
  inactive ones, and frames are redrawn only when the focus moves to
  another application.
- The desk keeps each frame directly below its content: a press that
  raises a window raises its frame first, and after a Left GUI drag (which
  the router performs on the content alone) the frame follows it.
- A primary press on a frame focuses and raises its application without
  reaching the router; on the title bar it also starts a move of frame and
  content together, which ends with the button. The border focuses only.
- Alt-Tab (either Alt) moves the focus to the next application and raises
  it. The Tab press and its release are kept from the windows; the window
  left behind is told that Alt went up, so its keymap never keeps Alt
  held. Tab without Alt reaches the terminal (WolfShell's completion,
  ADR-0330).
- WolfMonitor is a second application: a 34x8 terminal window at the top
  right showing processors, free and total memory, PCI devices, the
  screen, the number of commands run and whether ACPI power-off is
  available. It is refreshed whenever a command reads the boot facts. It
  runs no program; its keymap follows the layout like the terminal's.
- The compositor holds eight windows: the status bar, two applications and
  their frames, with room to spare.

## Evidence

- Host tests: frame drawing (4), and desk tests for frame placement and
  order at 800x600 and 640x480, WolfMonitor's text and command count,
  Alt-Tab focus, raise and released Alt, title-bar moves with the frame,
  border presses that focus without moving, and clicks that raise the
  frame with its window.
- QEMU (the desktop session P0 step): after the ADR-0328 and ADR-0330
  checks, Alt-Tab must focus WolfMonitor, a drag on its title bar must
  move it, a screendump must show its title bar in the active colour at
  the new place, the terminal's in the inactive colour and the background
  where WolfMonitor was, and Alt-Tab must return to the terminal before
  `poweroff`. The colours are read from `window_frame.rs`.
- Emulator evidence only: QEMU's i8042, PS/2 mouse and std VGA.

## Not decided here

- Closing, minimising or resizing windows, and opening new ones.
- Keyboard moves of windows and a taskbar.
