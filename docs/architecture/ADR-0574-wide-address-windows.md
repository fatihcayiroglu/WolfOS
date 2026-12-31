# ADR-0574: Address space without memory, large blocks and large files

## Context

Go reserves 64 MiB pieces and more, ripgrep and Python map files, and thread libraries keep a page
that nobody may touch below each stack. WolfOS gave a program memory only whole and at once, in one
narrow window of addresses, at most 16 MiB in one call; a file was read into memory whole.

## Decision

- The kernel gives a program that asks for it a second, wide window of addresses. In it pages may be
  *kept*: they are nobody's memory and any touch of them is a fault that says so. Nothing is counted
  against the program's memory until a page is taken. The tables for kept pages are counted.
- W^X holds as before: no page is ever writable and executable. A page that a Windows program asks to
  be both is turned from one to the other by its faults, in WolfBridge.
- Mapping goes in parts of at most 4096 pages, so that one call is short however much is asked for.
  A block that does not become whole is given back.
- In WolfBridge `VirtualAlloc` keeps and takes separately, guard pages work, and stacks have their
  reserve, their guard and what `SetThreadStackGuarantee` asks for; a stack that is used up raises
  the exception that Windows has, on the pages kept for that.
- Where the wide window begins is chosen by chance. A 64-bit program that cannot be moved gets the
  address it was linked for.
- A file over 2 MiB that is opened for reading stays on the volume, and is read in parts of 256 KiB,
  eight of which are kept. Who writes to it gets it whole, as before. The largest is 512 MiB.

## Evidence

Host tests of `user_wide`, `user_heap` and `winpe::pages`. `real.exe` keeps 4 GiB and takes three
pages of it, closes and guards pages, writes code and runs it, has blocks of 48 MiB, uses up a
thread's stack, and reads a file of 5 MiB across its parts.

## Limits

- What is kept is not shared between processes. A map of a file is a copy that is written back.
- WolfLinux and WolfDarwin do not use the wide window yet.
- QEMU evidence only.
