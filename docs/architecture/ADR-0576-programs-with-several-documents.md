# ADR-0576: Programs with several documents, and what MFC asks for

## Context

A large part of older and present Windows programs is made with MFC. They link with some two hundred
functions whether they use them or not, show their documents as windows inside one window
(MDI), collect lines in a path before they draw them, and treat the clipboard as an object. A
program that lacked one of these ended when it called it. WinMerge is the example.

## Decision

- **`MDIClient`** is a class of `user32` as the others are. It keeps the documents in the order they were made, the one in front,
  the list at the end of the window menu, and where the next document is put. `DefFrameProc`,
  `DefMDIChildProc`, `TranslateMDISysAccel`, `TileWindows` and `CascadeWindows` are the frame's and the
  documents' part. A document that fills the frame has its frame outside of what is seen, its
  name in the frame's title, and two buttons in the menu bar. A child with a thick edge is
  made larger and smaller by it.
- **Paths** in a device context: lines, curves, polygons, rectangles, ellipses and round corners are
  collected in pixels between `BeginPath` and `EndPath`; then drawn, filled, made a region or a clip, or read.
- **The clipboard as `IDataObject`**: `OleGetClipboard` gives what is there at the time it is asked;
  `OleSetClipboard` takes all that an object has at once, so that it stays when the program ends.
- **Values of automation**: `VariantChangeType` between numbers, truth, dates and texts; what cannot be is
  said to be of the wrong type or too large.
- **Order of a new window**: it is among its parent's children only after it has agreed to `WM_NCCREATE` and
  said its size; MFC's split windows ask their parent in between and do not expect themselves.
- **The font Marlett** has the signs of windows where others have letters; they are drawn from the
  fonts that are there. A bar of tools that lets its parent's field through has a field of
  its own under it, as not every parent paints one.
- **What is not there is said to be so**: objects of other processes, type libraries, properties of
  the shell, help files. None of these pretends to have worked.

## Evidence

- `tests/windows/office` makes a frame with documents, puts them in front, beside each other and away, uses their
  menus and keys, collects and fills paths, reads the clipboard as an object, turns values into others,
  and compares the signs of Marlett with what they show. It ends without a failed check at both widths, as a
  part of `scripts/qemu_desktop_windows_smoke.py`, with one processor and with two.
- `user/winpe/src/words.rs` (order of names with numbers, addresses, values) is tested on the host.
- WinMerge 2.16.40, as its makers published it, opens two files, shows both beside each other with what differs, the
  lines that only one has, the map of the places, the state of each and its menus and tools. This was looked at;
  it is not a part of CI, as the program is not fetched there.

## Limits

- Documents cannot become icons. Text in a path is not collected.
- `SetDllDirectory("")` leaves the current folder among those that are searched.
- Drag and drop of objects stays between the program's own windows.
- Seen in QEMU only.
