# ADR-0582: Documents, undo and messages as objects for macOS

## Context

After ADR-0581 the windows of an application are there. Most applications for macOS are of documents: AppKit opens,
saves and closes their files, and asks before anything is lost. What they build on was missing in WolfDarwin: undoing,
messages that are kept and sent later, work behind the first thread, and a part of the C library.

## Decision

- **Messages as objects** (`user/darwin/src/found/invoke.rs`): `NSInvocation`, `NSMethodSignature`, `NSProxy` and
  forwarding. Where each argument goes is worked out from the published type encodings by `user/macho/src/calls.rs`,
  which is pure and tested on the host.
- **Undo** (`found/undo.rs`): `NSUndoManager` with groups inside each other, one for each event, and names in the menu.
  Text views take part in it.
- **Work** (`found/work.rs`): `NSOperation`, its queues, what waits for what, and stopping before it began.
- **Documents** (`kit/document.rs`): `NSDocument` and `NSDocumentController` read what `Info.plist` says of the kinds of
  files. A file is written beside the old one and then takes its place. A change is counted by its undo, so taking
  everything back makes a document unchanged. Windows ask before they close, and so does the end of the program.
- **Drawing**: shades (`NSShadow`, `CGContextSetShadow`), layers that are seen through as one, glyphs by number.
- **Clipboards** with names, with any kinds, and with kinds that are given only when asked for. The one that all share
  still has text only; other kinds are known within the program.
- `old.rs` has what older programs ask of the C library: `OSAtomic`, `CC_SHA1`, hash tables, `long double`.
  `AuthorizationCreate` and others that would give more rights refuse with the published error.

- **Programs from before macOS 10.8** begin with a piece of their own that calls `main` (`LC_UNIXTHREAD`). They find the
  words of the command on the stack, as that piece expects them.
- **Faults are told of**: a program that ends by a fault first says in which library it was, how far in, and from where
  that was called. The program still sees nothing of the handler that does so, and handles faults itself if it wants to.

The Wayland server left something out that came up here and is not of macOS: a key such as Alt that goes down in one
window and up in the next was held for ever in the next. Every program with windows of Linux's had that.

## Evidence

- Tests on the host: `user/macho` (calls), `user/cocoa` (shades, texts that mean the same), `user/linuxabi` (the key
  that is held no more).
- `tests/mac/old.c` begins like those older programs.
- `make desktop-mac-smoke` in QEMU, on one processor and on two: `paper.app` (`tests/mac/paper`) looks at all of the
  above, and in its window a text is written, saved under a name, changed, kept when closing is called off, and saved
  when it is asked for at the end; the file has it all.

## Limits

- No versions, no saving by itself, no iCloud; `NSFileCoordinator` coordinates within the program alone.
- Dragging into and out of windows for macOS is not there. Printing is not there: `print:` does nothing.
- `NSShadow` in the attributes of a text is not drawn; blend modes besides the usual one are not there.
- There was no Mac to compare with; QEMU evidence only.
