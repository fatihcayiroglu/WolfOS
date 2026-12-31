# ADR-0584: Published programs in Swift, and what they ask of Foundation

## Context

Until Swift 5 a program for macOS had Swift's own library in it, and that library sits on the Objective-C runtime,
on `dispatch` and on Foundation in ways that programs in Objective-C seldom do: its classes are made while it runs,
its arrays and texts are given to Foundation as classes of its own, and it reads the runtime's records itself.
SwiftFormat 0.35.0 and SwiftLint 0.25.0 (both MIT licence, for Intel) were taken as they were published. They are not
part of WolfOS and not in its repository; tests fetch them, compare their SHA-256, and run them only inside WolfOS.

## Decision

- **The runtime** (`user/darwin/src/objc.rs`, `swift.rs`): Swift makes and counts its own objects, so nothing of
  ours is in front of them: what our classes keep for one is found by whose it is, and weak references ask Swift
  whether it still may be held. Classes can be made while a program runs. Numbers of 16 bytes, `long double`, where a
  letter ends and the memory's zones are what its library asks for besides. Swift's library itself is the program's.
- **Queues** (`user/darwin/src/dispatch/`): written anew. Queues that aim at others, groups, semaphores, sources for
  time, files, signals and processes, blocks that can be waited for and cancelled, bytes in pieces, reading and
  writing of files. A thread is begun when more jobs wait than threads are idle.
- **What programs read and write**: regular expressions, JSON, base 64, addresses with their parts and escapes,
  XML (`user/macho/src/{pattern,json,base64,address,xml}.rs`), decimal numbers (`decimal.rs`) and calendars, dates and
  their formats (`calendar.rs`). These are plain Rust without anything of the system, tested on the host with cut and
  broken inputs. What an XML document names outside of itself is never fetched, and entities are not nested.
- **What holds objects**: tables and sets that hold weakly are emptied when an object goes; until now they kept its
  address, which was a fault. Larger sets find by `hash`. Ordered sets, index paths, units and measures, names of
  persons are there.
- **A program's own kinds** of arrays, tables, sets, texts, data and stores of text: every such class has a few
  messages that all others can be made of. What WolfDarwin does with one that is not its own now goes through these
  alone, for changes too; before, a change went to a place the program never saw. A change of many at once is made on
  a stand-in, and what is different then is told to the program's own. `NSTextStorage` tells what was edited, where
  and by how much, before its views are told.
- **Data made of a program's memory** give it back when they go, and not at once.
- **Core Graphics**: round corners, several areas at once, layers, tiles, colours left out of a picture. `backtrace`.

## Evidence

- Host tests of `user/macho` and `user/cocoa`.
- `tests/mac/queues.m`, `reads.m` and `own.m`, and both published programs, in `make desktop-mac-smoke`, on one
  processor and on two, in QEMU: SwiftFormat puts a file in order, whose text is compared, and SwiftLint lists its rules.

## Limits

- SwiftLint's `lint` needs `sourcekitd` of Apple's Xcode; without it the program ends itself, and says so.
- Programs that bring Swift's library beside them, SwiftUI, Metal and programs for ARM64 were not tried here.
- Time zones are fixed offsets without a table of summer times. Words of dates and units are English.
- Counters shared by name (`sem_open`) are refused with `ENOSYS`; names of C++ are not taken apart (`__cxa_demangle`);
  `NSFileSecurity`, `NSDataDetector` and `NSLinguisticTagger` are not there, which is said when one is used.
- There was no Mac to compare with; QEMU evidence only.
