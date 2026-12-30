# ADR-0544: WolfDarwin runs programs built for macOS

## Context

WolfBridge runs programs for Windows and WolfLinux programs for Linux. A program
for macOS is another kind of file, a Mach-O file, and never calls the kernel
itself: it calls `libSystem`, which Apple alone has and which may not be copied.
What WolfLinux has already, memory, files, processes, threads, signals and
sockets behind Linux' system calls, is all such a library stands on.

## Decision

- `mac PROGRAM WORDS` is the program `linux` (ADR-0541) once more, with another
  root folder, `data/mac/`, and one more thing in it: a program for Linux,
  `user/darwin`. When `mac` is to run a Mach-O file it starts that instead, and
  tells it the file's path. Each of the two is still a program without any
  right of its own, and the kernel only knows that `mac` may use the low
  addresses, as `win` and `linux` may.
- `user/darwin` is what `dyld` and `libSystem` are on a Mac. It puts the file's
  segments in memory, puts addresses right by both ways a file can say them,
  looks up the names the program asks for, calls its first functions and `main`.
  It lives in the program's own memory, so `fork` copies it with the program,
  and its functions are called as any others, without a way into another world.
- The functions are written anew, in Rust, from what Apple and the standards
  publish about them: names, numbers, layouts. None of Apple's code or headers
  is used. There are more than 600 of them: text and memory, streams with `printf` and
  `scanf`, files and folders, time, threads with their variables, locks and
  semaphores, signals, processes with `posix_spawn`, mathematics.
- What is thrown goes back through the program's functions by the tables every
  program has for that, the short one and DWARF's. With that panics in Rust are
  caught, and so is what C++ throws: how it is held, whose type takes it, and
  `dynamic_cast` are here too.
- Of the C++ library most is in the programs themselves. Here is what is not:
  `std::string`, the errors, numbers as text, and `std::cout` with its like, laid out
  as libc++ is published.
- Sockets are Linux' with Darwin's addresses, choices and flags put in its words.
  `kqueue` stands on `epoll`, `eventfd` and `timerfd`. `getaddrinfo` asks by its own
  letters what `mac` answers as WolfOS looks names up for every program. What
  leaves the machine needs the person's leave, as for every other program.
- A name can also be the program's own, if the file says that anybody may have
  it. Then the program's is meant.
- A name that is not there is no reason not to start: the program ends when it
  calls it, and says which. What a program can do without, by asking for it
  weakly or with `dlsym`, it is told is not there.
- What needs no machine is in `user/macho`, without unsafe code and with host tests:
  the file, what is to be put right in it, dates, and Darwin's numbers and records
  beside Linux'. `printf` and `scanf` are those of WolfBridge, which know now how
  Unix writes.

## Evidence

- `make desktop-mac-smoke`: on one processor and on two, `check` tries the
  functions in nine groups, once put right the older way and once the newer. ripgrep
  14.1.1, fd 10.2.0 and jq 1.7.1, as their projects published them for macOS and
  pinned by SHA-256, search the disk and reformat a file. Ninja 1.12.1, in C++,
  builds four files, nothing when asked again, and only the one that is not up
  to date after a change to what it alone has read. `throws` tries what C++ throws, again
  in both ways, `kit` Rust's own library for macOS: panics, threads, files, sockets,
  processes, and `net` sockets, `kqueue` and names within the machine. A program that
  breaks its memory ends alone, and `linux` says that it is not for it.
- `scripts/mac_net_smoke.py`, a part of `make e1000e-desktop-smoke`: `net` calls the host
  over QEMU's 82574L and is called, both only once that was allowed, and looks up a
  name on a network made there.
- `wolfos-macho`'s tests, also with files changed at every byte.
- `scripts/mac_programs.py` builds the test programs with clang and LLVM's linker
  and a header of our own.

## Limits

- Only for x86-64, not for Apple's own processors, and only for programs in the
  terminal: there is no Cocoa and nothing to draw with. Libraries a program
  brings along are not loaded.
- Of the C++ library there are no streams but those three, and only for what
  goes out, no `std::thread`, no file system and no locale but C's. Nothing can be
  thrown out of a function that the library itself calls, as `qsort` does.
- What is expected of the functions is what is published about them. There was
  no Mac to ask.
- Published programs use what every Intel Mac's processor has, SSSE3 and SSE4.1
  among it, without asking. On one without they end with an illegal instruction.
- The time zone is UTC, the language C's, and there is one person. A file's date
  can be set to now, not to another. `kqueue` knows files, timers and what the
  program reports itself, not signals, processes or changes of files. Mach's own
  calls are not there. An address's name is not looked up. What WolfLinux can not do (ADR-0541 to ADR-0543)
  can not be done here.
- QEMU evidence.
