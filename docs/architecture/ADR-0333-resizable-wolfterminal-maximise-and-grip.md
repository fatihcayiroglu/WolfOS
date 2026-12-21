# ADR-0333: Resizable WolfTerminal, maximise and grip resize

## Context

ADR-0332 gave every desktop window minimise and close buttons and a
taskbar, but deferred maximise and resize: WolfTerminal's grid was a
compile-time `COLS` x `ROWS` and the compositor could not change a
window's size, so the terminal always opened and stayed at 100x40 cells.

## Decision

- `Terminal<COLS, ROWS>` keeps its compile-time size as a capacity and
  uses a runtime `cols` x `rows` grid inside it (`size`, `resize`). Every
  cursor move, erase, insert/delete, scroll region, wrap and reset works on
  the grid in use. A resize keeps text in place from the top left without
  reflowing; when rows are lost below the cursor, the rows above it scroll
  off so the cursor's line stays in view. Cells outside the grid are kept
  as plain blanks, so growing again shows blanks, never stale or coloured
  cells. The scroll region becomes the whole new grid; a reset (`ESC c`)
  keeps the size. Out-of-range sizes are refused with nothing changed.
- The renderer draws the grid in use and checks the target against it.
- The compositor can resize an editable window in place (`resize`): the
  buffer it was added with must hold the new size, the owner redraws the
  whole image at the new pitch, translucency demotes the window from
  opaque, and both the old and new areas are repainted.
- `TerminalWindow::open_grid` opens a window using part of its grid, and
  `resize` changes it, rolling the terminal back if the compositor refuses.
- WolfTerminal's grid capacity is the largest desktop's work area:
  133x52 cells (800x600, minus the status bar, the taskbar and the frame).
  It opens at 100x40 as before. WolfMonitor and WolfSettings lay out fixed
  text and stay fixed-size.
- A resizable frame (`window_frame::draw_resizable`, `part_resizable`)
  adds a maximise button between minimise and close and a 5-pixel grip
  strip along the bottom with marks in its corner. A press on the strip or
  the right edge starts a resize; the frame's bottom-right corner follows
  the pointer and the grid snaps to whole cells, between 20x5 and the
  largest grid that fits the screen.
- Maximise puts the frame at the work area's top-left corner with the
  largest grid that fits; pressed again it restores the saved corner and
  grid. A grip drag ends the maximised state. Closing WolfTerminal brings
  it back at its first size and place. The taskbar stays above it.
- The session reports `WOLFOS_DESKTOP_RESIZE window=2 cols=C rows=R
  maximized=0|1` when the button is let go, before the `MOVED` line a
  maximise or restore brings.
- The QEMU desktop-session smoke maximises WolfTerminal with its button,
  checks a screendump (active frame at the work area's corner, terminal
  content reaching the far corner, taskbar on top), restores it and
  shrinks it by its grip strip to 80x34.

## Consequences

- WolfTerminal's pixel and frame buffers grow to the largest grid
  (about 1.7 MB each, static).
- The largest grid makes WolfTerminal's window about 28 KB. Built or
  copied on the 128 KiB boot stack it overflowed into the guard page (a
  double fault before the desktop showed, caught by the first QEMU run).
  So the window is built at compile time in the session's static
  (`TerminalWindow::closed`, a const constructor) and opened there in place
  (`open_in_place`); the desk only borrows it and stays about 7 KB (a host
  test keeps it under 16 KB). `ESC c` resets the terminal in place instead
  of building a new one. `scripts/kernel_stack_frames.py` reads the normal
  kernel's disassembly and fails the desktop-session step when any
  function needs more than a 32 KiB stack frame.
- Text is not reflowed on resize; a line cut by a narrower grid stays cut.
- Window frames other than WolfTerminal's are unchanged.
- Evidence is host tests and QEMU only; nothing here is validated on
  physical hardware.
