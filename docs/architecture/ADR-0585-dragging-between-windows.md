# ADR-0585: What a person drags goes from one window to another

## Context

Programs for Linux and Windows could drag within their own windows (ADR-0572, ADR-0575). Nothing went from one
program to another, nothing came from WolfFiles, and macOS programs could not drag at all.

## Decision

- **The desktop carries it** (`model/src/carried.rs`, `kernel/src/terminal_window.rs`): one text or the paths of
  files, one a line, at most 4 KiB. `DRAG` (108) begins it, and `DROPPED` (109) reads it. Events of kind 10 say that
  something is over a window, left it or was let go there, and to who gave it that it is over.
- **What a program may do**: it begins only while the person holds the first button down that was pressed in its
  window. The window below learns that there is a text or files, and nothing of what is in them until it was let go
  over that window; no other window can read it. Escape ends it, and so does the end of the program that gives.
- **It is always a copy.** Nothing is moved or removed at who gave it. A file's name gives no right to the file: who
  may not open it still may not.
- **WolfFiles** gives what is marked, or the row that is dragged. **WolfEditor** opens a file and takes a text where
  the pointer is.
- **Linux** (`user/linuxabi/src/wayland/drag.rs`): offers and sources of `wl_data_device` go beyond the program, with
  `text/uri-list` for files.
- **Windows** (`user/win/src/{ole,older,shell}.rs`): `IDropTarget` gets an `IDataObject` with a text or `CF_HDROP`,
  which answers `E_PENDING` until it was let go; windows of older programs get `WM_DROPFILES`. `DoDragDrop` gives to
  others.
- **macOS** (`user/darwin/src/kit/drag.rs`): dragging sessions, `dragImage:` and `dragFile:`, the messages for
  destinations with a window's delegate, items of pasteboards, rows of tables given and taken, and text views that
  take. A file on a pasteboard is found by its old name (`NSFilenamesPboardType`) and its new one, whichever it was
  put there with.

## Evidence

- Host tests of the model, the desktop's window calls and WolfLinux's Wayland.
- `make desktop-drag-smoke`, on one processor and on two, in QEMU: a program for each system gives a text and a file
  to each of the three, itself too, and takes a file from WolfFiles. Each reads the file at the path it was told. A
  text let go beside them goes nowhere. An older window takes files alone, and a row goes from a table to a text view.

## Limits

- Until it is let go, a program can't know what the text or the names are, only which of the two it is.
- Who gave it learns that a window has it, not whether that window made something of it.
- Pictures, formatted text and a program's own formats stay within the program. WolfFiles takes nothing yet.
- On the Mac's side a text view gives no selection, and outline views neither give nor take.
- There was no Mac or Windows machine to compare with; QEMU evidence only.
