# ADR-0438: 8 MiB of memory for a desktop program, and a real stack

## Context

A desktop program could map 256 KiB (ADR-0350): less than one window's
pixels at 640x480. Its stack was the one page it starts on, and a Rust
program had no allocator, so no `Vec` or `String`.

## Decision

- The heap window is eight page tables, 16 MiB. A process may map 2048 pages
  (8 MiB), 1024 in one call. A table is hung from the image's page directory
  when its first page is mapped, and only if that entry is free.
- The frame behind each page is still recorded apart from the page tables, now
  in one frame beside each table that no page table names. A kernel copy to or
  from a heap page is allowed only for the frame recorded for the very entry it
  walked through; before, any frame of the heap would do.
- MEM_MAP leaves the kernel 4 MiB of free frames, so programs that map all they
  can don't stop the next one from starting.
- W^X, the guard page on each side, zeroed pages, shared regions, and the
  return of every frame at a program's end are as they were.
- The C and Rust start-up code maps a stack of 16 pages, which has a guard page
  below it, and moves to it before `main`. Without memory for it the program
  runs on its first page as before.
- C: `malloc` serves up to 4 MiB in one block and 2 MiB of small ones. Rust: the
  SDK has a global allocator, so programs use the `alloc` library through
  `wolfos::alloc`. A freed block is kept for the next of its size; one above
  16 KiB goes back to the kernel.

## Evidence

Host tests cover regions across page tables, the window's last page, running out
of frames at each step, and both allocators. `make desktop-session-smoke` runs
`heap` (the limits, and a READ across two page tables), `rinfo` (a list grown to
400 KB, copied and sorted) and every C and Rust program on its new stack, and
counts each frame back.

## Limits

- A program's code and data are still at most 29 pages, and its file 32 KiB.
- Pages are taken when they are mapped, not when first touched, and nothing is
  written out to a disk.
- The Rust allocator keeps small blocks until the program ends.
- QEMU evidence only.
