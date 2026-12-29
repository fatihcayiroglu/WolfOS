# ADR-0495: All windows side by side

## Context

With several windows open, those behind others were found only one by one with
Alt-Tab, and nothing showed which desktop had what.

## Decision

- Left GUI+Tab, or the secondary button on the taskbar, opens the task view: a
  picture of every window on the desktop shown, minimised ones too, all equally
  small, and above them the four desktops with how many windows each has.
- The arrows and Tab choose, Enter goes to the window, Delete closes it, 1 to 4
  shows another desktop, with Shift the window is put there. Escape goes back.
  With the mouse a press goes to a window, its cross closes it, and a window
  carried to a desktop is put there. WolfEditor with unsaved text is gone to
  and asks, as ever.
- The pictures are not copies. The windows are drawn again, smaller, by the same
  painter: `Painter::shrink` makes the units of what it draws smaller whatever
  zoom the window has. They need no memory of their own, are as sharp as the
  screen allows and go on changing.
- Changes in a window repaint its picture only. `Compositor::touched` says which
  windows are where something changed, hidden or not.
- `wolfos_model::overview` tries every number of columns and takes the one with
  the largest pictures, never larger than the windows.
- The screen reader says the window chosen, and the magnifier follows it.

## Evidence

Host tests cover the places for random screens and windows, pictures at several
scales, that a changed picture is the same as one drawn anew, that the desktop is
the same pixel for pixel after closing the view, and keys and mouse.
`make desktop-session-smoke` finds a minimised window with it in QEMU.

## Limits

- It is on the screen with the taskbar, and has the windows of both screens.
- Windows on other desktops are counted, not shown, until that desktop is.
- Where two windows overlap, a change in one repaints both pictures.
- QEMU evidence only.
