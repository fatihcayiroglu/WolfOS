# ADR-0581: Archives, nib files and bindings of programs for macOS

## Context

WolfDarwin's AppKit (ADR-0560) had the windows that a program makes in its code. Most applications for macOS make none:
their menus and windows are in nib files, which are archives of objects, and `NSApplicationMain` loads the first.

## Decision

- `NSKeyedArchiver` and `NSKeyedUnarchiver` (`user/darwin/src/found/archive.rs`) write and read the published form: a
  binary property list with numbers for objects (`user/macho/src/plist.rs`). Objects that are there twice, or have each
  other, come back so. A reader that asks for secure coding is given only the classes it names.
- `NSNib`, `NSBundle` and `NSApplicationMain` load compiled nib files (`kit/nib.rs`): windows, menus, the controls and
  views of ADR-0560, rules for the layout, the program's own classes, and outlets, actions and bindings. A class that
  nobody has becomes its nearest known parent, and that is said.
- Bindings (`kit/bind.rs`) go both ways: what a value becomes is shown, what a person changes is told back. There are the
  five published transformers, the program's own, and the controller of the person's choices.
- `NSWindowController`, `NSViewController` and `NSSegmentedControl` are new.
- Each method of WolfDarwin's own classes says what it takes and gives, worked out by the compiler from the function
  itself (`objc.rs`). Values asked for or set by name need it: before, a truth of ours was taken for an object.

An archive is a file of the program's. A number that leads nowhere, a class of another kind and a depth without end are
errors of the program that reads it.

## Evidence

- `user/macho` tests on the host: property lists written and read again.
- `make desktop-mac-smoke` in QEMU, on one processor and on two: `hut.app` (`tests/mac/hut`) has three nib files, made by
  `scripts/mac_nibs.py` with the names published files have. It puts objects into archives and takes them out, looks at
  all that its files say, and is used in its window.
- By hand, on the development machine without a desktop: the 98 nib files of Hex Fiend 2.6 were read. All were gone
  through; where one binds to its program's classes, which were not there, it said which value was missing.

## Limits

- Storyboards and the `NIBArchive` form for iOS are not read; a program whose windows
  are in a storyboard is told so.
- Of localised nibs those in `Base.lproj` or the language of development are shown.
- A key path of several parts is watched as a whole on its object, not at each part.
- `NSArrayController` and other controllers besides that of the choices are not there. There was no Mac to compare
  with; QEMU evidence only.
