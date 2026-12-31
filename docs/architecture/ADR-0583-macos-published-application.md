# ADR-0583: A published application for macOS works with its window

## Context

The programs for macOS that WolfDarwin was tried with were written for it. An application that others published shows
what those do not ask for. Hex Fiend 2.6 (BSD licence, for Intel, from 2016) was taken: a program of documents with a
framework of its own, views it draws by itself, and the updater Sparkle. It is not part of WolfOS and not in its
repository; it was only run, unchanged, inside WolfOS.

## Decision

- **Other programs** (`user/darwin/src/found/task.rs`): `NSTask`, `NSPipe`, `NSFileHandle`, and what a request for an
  address is told by. `tree.rs` goes through folders (`fts`). `NSFileManager`, `NSUserDefaults`' functions in C and
  what `err` and `warn` say are there as well.
- **What is not there is said when it is used**, not at the start: a class that a library names and nobody has is a
  stand-in that throws with its name when an object of it is asked for. `NSClassFromString` does not find it. Functions
  for more rights, signing and keys refuse with the published errors, as before.
- **Where a program ended**: what is thrown and taken by nobody is told with what had called it, as faults are, and so
  is a program that Ctrl+\ ends. `NSZombieEnabled=YES` keeps objects that were let go of, and a message to one says
  what it was. Both changed how the errors below were found: each took one look.
- **Rules of AppKit and Foundation** that came up, each with a test in `tests/mac/paper` or `tests/mac/hut`:
  - an `init` with more words does not call the plain `init`, which a program may have made out of the former;
  - `alloc` asks `allocWithZone:`, where a class says whose objects its own are;
  - `isEqualTo:` works for what has no order; the makers of `NSMutableCharacterSet` give sets that can be changed;
  - `CFMakeCollectable` lets go of nothing;
  - setting a font turns the letters upright in a view that counts from the top;
  - a view in an `NSSplitView` whose size the program sets keeps it, and the others have the rest;
  - a cell of a table's column is not the table's own; cells know what is drawn behind them;
  - without another wish, the keys go to the first view that the program draws itself;
  - rows are found by typing how they begin.
- **Waiting for nothing**: the letters of all fonts are looked up once and not kept one by one, which kept a
  processor busy for as long as it was watched; one function locked the fonts twice and waited for itself; a key held while its window closed
  made the program turn round without rest.
- **The last window**: menus are in the windows here, so a program without any could not be reached again. It ends two
  seconds after the last one closed, as if it was told to, and may still refuse. On macOS it would stay.

## Evidence

- Tests on the host: `user/cocoa` (all letters are asked for and none is kept), `paper`, `hut` and `tasks`.
- `make desktop-mac-smoke` in QEMU, on one processor and on two, with `tasks` (`tests/mac/tasks.m`) in it.
- By hand in QEMU, not in CI: Hex Fiend writes bytes in its two panes, finds some, shows them as a number, saves, opens
  its menus and ends with 0; it rests at 0 % between keys.

## Limits

- One application of one version is no promise for others. Updating by Sparkle does not work: `NSURLDownload`,
  `NSXMLDocument`, `WebView`, bzip2 and xar are not there, and it says so.
- Files cannot be dragged into its window. Dividers between panes of its own find panel were not compared with a Mac.
- There was no Mac to compare with; QEMU evidence only.
