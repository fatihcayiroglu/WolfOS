# ADR-0560: programs for macOS open windows

Status: accepted.

## Context

WolfDarwin (ADR-0544) ran programs of the terminal. Nearly every other program for
macOS is written in, or on top of, Objective-C: its runtime finds a method by its name
while the program runs, Foundation gives it texts, lists and an event loop, and AppKit,
CoreGraphics and CoreText its windows, drawing and letters. A published program names
those three libraries and expects their classes to be there with what they do.

## Decision

- **All of it is our own**, in Rust, in the same program that is `libSystem`: what is
  published about each class and function, and nothing of Apple's. A program that asks
  for a class, a method or a function that is not there is told which, and ends.
- **The runtime (`objc.rs`)** reads the classes, categories, protocols and fields a
  compiler wrote into the file, in both forms there are, and makes room for its own
  parents' fields. Counting who holds what, weak references, pools, exceptions, blocks
  and `forwardInvocation:`'s simple case are here too. Classes of ours are written as a
  table of names and functions, and are classes like the program's: it can derive from
  them, put its methods over theirs and add to them.
- **Foundation (`found/`)**: texts, numbers, dates, lists, tables and sets, data, files,
  notifications, timers and the event loop, threads and queues (`dispatch`). A
  CoreFoundation object is the same object.
- **Drawing (`draw/`, and `user/cocoa` without unsafe code)** is done by the processor:
  paths, lines with their joins and dashes, clips, gradients, pictures, and letters with
  WolfOS's own fonts. There is no graphics library beneath it.
- **AppKit (`kit/`)**: the application and its events, windows with sheets and panels,
  menus with their keys, views, fields with an editor, buttons, pop-up lists, sliders,
  tables, tabs, boxes, split and stack views, dates, colours and fonts, and what asks
  for files.
- **Where views go** is solved by the simplex method in the form of Badros, Borning and
  Stuckey (`user/cocoa/src/solve.rs`). Rules that share nothing are solved apart, so
  that what goes across is not mixed with what goes up.
- **To WolfOS it is a client of WolfLinux's Wayland server** (ADR-0558), in its own
  process. So it has the rights of every other program and no more, and the kernel has
  no new call. The menu stands in the window, as WolfOS has none at the top of the
  screen, and its keys are Ctrl's where a Mac's are Command's.
- **Panels for files show what `mac` lets the program see**: the files of
  `data/mac`, not the person's.
- `std::thread`, its locks and `std::system_error` join what is here of the C++ library.
- **A window hears which modifiers are held** with each key and with the keyboard
  itself, in a byte of the event that was empty: Ctrl held while one window goes
  and the next one gets the keyboard counts there. 64 events wait for a program
  that is busy, not 32.
- **A held key is written again** only once the server has told all that a person did
  before, and only in the window it was pressed in.
- `TIME` also says hundredths of a second (ADR-0433). Programs for Linux and Windows
  used to guess them, and their time of day jumped by up to a second soon after they
  started.

## Evidence

- `cargo test -p wolfos-cocoa`: paths, covers, letters, lines of text, editing, keys,
  pictures and the solver, also with random rules.
- `make desktop-mac-smoke`, on one processor and on two, with the screen looked at:
  - `objects` and `counted`, one program in Objective-C with a person counting and with the
    compiler doing it, try the runtime and Foundation.
  - `windows` is ours. It is typed in, clicked, its slider is moved, its list, table,
    menu, sheet and panel for files are used, and words are copied and pasted. It looks
    itself at what was done and ends with 52 only if all of it is right.
  - `controlgallery` and `histogram`, libui's examples as its project published them for
    macOS, pinned by SHA-256 and built with Apple's own tools, are used in all their parts.
- `throws` tries C++'s threads, locks and errors, and what `std::shared_ptr` counts with.
- By hand, once, in QEMU: libui's drawtext, datetime, timer, cpp-multithread and test open
  and draw.

## Limits

- QEMU evidence, and only for x86-64. What an ARM64 Mac's programs would need besides:
  a processor of that kind for WolfOS to run on, or a translator, which does not exist.
- There was no Mac to compare with. What is not published about AppKit, such as the exact
  sizes of its controls, is our own choice.
- Windows are drawn from code: there are no nib files or storyboards, no SwiftUI, no Swift
  library, no CoreAnimation layers, no OpenGL or Metal, no web view, no printing, no
  drag and drop, no input methods, and nothing of sound or pictures beyond PNG, JPEG and BMP.
- Letters are of WolfOS's one family, whose bold, slanted and fixed forms are made from
  it. Scripts whose letters join are not joined.
- Four windows of at most 1024x768 for all programs. A larger one is made to fit.
- A program is one file: bundles with libraries of their own are not loaded.
