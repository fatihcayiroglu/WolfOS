# ADR-0358: Desktop programs that run wherever the kernel places them

## Context

The desktop launch maps a program's image into a free top-level slot of
the user half: its addresses are the ELF's link addresses plus that
slot's base, which the kernel picks at run time, and the kernel applies
no relocations (it takes static ET_EXEC images only). Assembly programs
address everything relative to RIP, so they run anywhere. The first C
program, compiled with `-fno-pie`, loaded string addresses as 32-bit
absolute constants and faulted on its first read when the desktop session
smoke ran it in QEMU.

## Decision

- C programs and the C runtime are compiled with `-fPIE
  -fvisibility=hidden`; Rust programs and the Rust SDK with
  `-C relocation-model=pie` and linked as plain executables
  (`--no-pie`). Code reaches code and data only relative to RIP.
- Words in the data segment that hold addresses (pointers in initialised
  data, the GOT a Rust program's calls into `core` go through) are listed
  at build time. build.rs links each program with `--emit-relocs`, takes
  every `R_X86_64_64` in `.data` and every GOT word, and links again with
  a table of them placed after them, so none moves.
- The start-up code (`crt0.S`, and `entry!` in Rust) compares where
  `_start` is with where it was linked and adds the difference to each
  listed word before anything reads one. Only the writable, never
  executable data segment is changed; W^X holds.
- The build fails on any other absolute relocation, a relocation outside
  the data segment, or a PLT. It also links every program a second time
  higher up and checks that the first, with its listed words moved, is
  byte for byte the second: what the start-up code does, checked before
  the program ever runs.

## Consequences

The kernel's loader stays as it is: static ET_EXEC only, every page
audited against the file, no relocation processing in the kernel. A
program's data pages differ from the file only in the words its own
start-up code adjusts.
