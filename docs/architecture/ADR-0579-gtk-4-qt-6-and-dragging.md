# ADR-0579: GTK 4, Qt 6, PDF and dragging in Linux programs

## Context

WolfLinux ran programs made with GTK 3 (ADR-0563) and Qt 5 (ADR-0566). Newer programs use GTK 4 and Qt 6. With the
wide addresses of ADR-0578 both open. A program that wanted to drag something was told that it was cancelled at once.

## Decision

- `scripts/linux_gtk4_programs.py` and `scripts/linux_qt6_programs.py` arrange unchanged programs of Ubuntu 24.04 with
  all their packages, each checked by its SHA-256: `gtk4-widget-factory`; Qt's example of an editor and qpdfview, which
  reads PDF by Poppler. Nothing of them is part of WolfOS.
- `wl_data_device.start_drag` drags (`user/linuxabi/src/wayland/drag.rs`). While the button is held the pointer belongs to
  what is dragged. What is under it is offered the kinds the program has; what may be done with it is chosen of what both
  sides can, by Ctrl (copy) and Shift (move) first. The picture the program has for it goes with the pointer.
- Only what the person holds in a window with a button can be dragged, and Esc, another window in front, or the end of
  the window or of the source end it. What is asked for goes by a pipe from the program to itself: the desktop and other
  programs do not see it.
- Printing is the toolkits' own: into a PDF file.

## Evidence

- `user/linuxabi` tests on the host: a drag with its picture, choices, drop and end; five ways in which nothing is dropped;
  random requests that begin with something dragged.
- `make desktop-gtk4-smoke` and `make desktop-qt6-smoke` in QEMU, on one processor and on two: controls are used; a text is
  written as PDF and printed as PDF, and qpdfview shows both; all memory is given back.
- `make desktop-gtk-smoke` and `make desktop-qt-smoke`: a word is dragged to another place in GTK 3's and in Qt 5's editor,
  and the file that is saved has it there.

## Limits

- What is dragged stays in the window it began in: not to another window of the program, another program or WolfFiles.
- There is no printer: paper needs drivers and a service that WolfOS does not have yet.
- GTK 4 and Qt 6 draw with the processor. There is no session bus for Linux programs, which GTK 4 remarks.
- QEMU only; no physical machine was tried.
