# ADR-0560: Programs for macOS open windows

Status: accepted.

## Context

WolfDarwin (ADR-0544) ran programs of the terminal only. A Mac program with a window
is written against Cocoa: Objective-C's runtime, Foundation, AppKit, Core Graphics
and Core Text. All of them are Apple's. WolfLinux has windows since ADR-0558.

## Decision

- **Cocoa is written anew in Rust**, in `user/darwin`, from what is published about its
  names, numbers and behaviour. None of Apple's code, headers, fonts or pictures is used.
- **Objective-C's runtime** (`objc.rs`): classes, categories, protocols and instance
  variables from the program's file and made while it runs, messages with every way to
  return something, forwarding, weak references, associated objects, exceptions, pools,
  blocks. The compiler may count who holds what, or the program.
- **Our own classes are tables** of a selector and a Rust function. What an object of
  ours keeps lies behind what the program sees of it.
- **Foundation** (`found/`): texts, numbers, dates, lists, tables, sets, data, notifications,
  observing values, run loops, timers, threads and dispatch queues. Core Foundation's
  objects are the same ones.
- **AppKit** (`kit/`): windows, views, events, menus with their keys, controls, fields,
  texts of several lines, tables, tabs, boxes, pictures, layout by constraints, and the
  panels for files, colours, fonts and messages. AppKit is for the program's first thread
  and raises an exception in any other.
- **It looks like WolfOS.** Shapes and colours are WolfOS's own, not macOS's, and texts are
  written with WolfOS's fonts. The program's menus are in a bar in each of its windows.
  WolfOS's frame moves and resizes them.
- **Windows come from WolfLinux's Wayland server**, so WolfDarwin has no new right and
  the kernel nothing new.
- **What needs no machine is pure** (`user/cocoa`, no unsafe code): shapes, painting,
  constraints (a simplex solver), lines of a text, sets of places, key maps.
- **What is not there is said.** A class that is not there lets the program start, and
  ends it with the class's name once it wants an object. A message nobody knows is
  an exception, as on a Mac.
- **C++ threads:** `std::thread`, its locks and conditions, `shared_ptr`'s counts.

## Evidence

- `cargo test -p wolfos-cocoa`, among it sets of places against a plain set over random
  changes, and constraints against their sums.
- `make desktop-mac-smoke`, on one processor and on two: `objects` tries the runtime and
  Foundation, counted by itself and by the compiler. `windows` looks at its own layout,
  controls, pictures and a table of 1000 rows, then is typed in, clicked, called by a
  menu's key and closed. libui's published examples (alpha 4.1, pinned by SHA-256): `timer` and,
  with threads in C++, `cpp-multithread` write lines; in `test` a table is used and a file's
  name is asked for. The screen is looked at.
- By hand, in QEMU: libui's `controlgallery`, `histogram`, `drawtext` and `datetime`, and the
  other pages of `test`.

## Limits

- QEMU evidence. There was no Mac to compare with. Only x86-64.
- No OpenGL, Metal, Core Animation layers or Core Image; no pictures read from files, no
  nib files, no printing, no sound.
- Texts of the panels are in English. No right-to-left texts and no input methods.
- Tables: no sorting by a click, no groups or outlines, no dragging of rows, no editing of
  cells without a view. No drag and drop anywhere.
- No drawing outside of `drawRect:`, no circular sliders, no calendar for dates, no sheets of a program's
  own (they are windows), no accessory views in panels. Of bindings only that of a list to choose from.
- A program can not move its window, make it large or fill the screen: the person does.
- The limits of ADR-0558: four windows for all programs, up to 1024x768.
- `std::call_once` and futures of C++ are not there.
