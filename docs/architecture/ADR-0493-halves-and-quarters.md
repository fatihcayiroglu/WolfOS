# ADR-0493: Windows in halves and quarters of the screen

## Context

Left GUI with Left or Right gave a window half of the screen, and forgot how
large it had been. Quarters had to be made by hand, and with the mouse a window
could only be maximised by its button.

## Decision

- A window can fill all of the screen, a half or a quarter of it, always the
  part without status bar, taskbar and caption. `wolfos_model::snap` has the
  parts and what leads from one to another.
- With Left GUI held, Left and Right give the half or, from a quarter, the
  quarter beside. Up goes from a half to its upper quarter, from a lower quarter
  to the half, else to the whole. Down goes the other way, then back to where
  and as large as the window was, and minimises one that fills nothing.
- With the mouse, a window carried by its title bar to the left or right edge
  gets that half, near the ends of the edge the quarter, and at the upper edge
  the whole. An outline shows which before it is let go.
- Carried away from its part a window has its own size again, held at the same
  part of its title bar. A few units of movement do nothing.
- A window that was moved or resized otherwise fills no part any more.
- A grid is of whole cells, so it can be some units smaller than its part and
  then stands at the outer corner. WolfSettings and WolfMonitor have one size:
  they stand there too, and never fill the whole.

## Evidence

Host tests cover the parts and arrows alone, and on the real desktop every part
by keys and by pointer, the way back, and all parts on four canvases.
`make desktop-session-smoke` carries a window to an edge with an emulated mouse
in QEMU.

## Limits

- Resizing one window does not resize the one beside it.
- Between two screens the pointer has to stop at the very edge.
- QEMU evidence only.
