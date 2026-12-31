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
- **What is not there is said to be so**: objects of other processes, type libraries, properties of
  the shell, help files. None of these pretends to have worked.

## Evidence

EVIDENCE

## Limits

- Documents cannot become icons. Text in a path is not collected.
- `SetDllDirectory("")` leaves the current folder among those that are searched.
- Drag and drop of objects stays between the program's own windows.
- Seen in QEMU only.
