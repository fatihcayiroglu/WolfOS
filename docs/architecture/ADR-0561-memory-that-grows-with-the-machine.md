# ADR-0561: A program's memory grows with the machine

## Decision

- A program may have **a quarter of the machine's memory** mapped at once, at least
  the 32 MiB it had since ADR-0456 and at most the 512 MiB one window holds. The
  limit is fixed when the program starts. It counts both windows together, and what
  is attached from shared regions, as before.
- **A window has 256 page tables** instead of 32: 512 MiB of addresses. The low window
  of programs that load others (ADR-0541) grows alike, from 4 to 516 MiB.
- **Which pages are mapped, and which are only borrowed, stands in the records** that
  each page table already had beside it, not in bits in the kernel's process table. So
  eight times the addresses cost the kernel no more for each process, and a table's
  record costs one frame only once the table is there. A search for room passes empty
  and full tables at a glance.
- `MEM_MAP` leaves the kernel, and programs that start, a sixteenth of the memory
  instead of 4 MiB; 4 MiB is the least.
- `MEM_LIMIT` (103) says how many pages the program may have. WolfLinux tells it in
  `sysinfo`, WolfDarwin in `hw.memsize`, WolfBridge in `GlobalMemoryStatusEx`; they
  told 32 MiB whatever there was.

What does not change: pages are fresh and zeroed, never written and executed at once,
regions have a guard page on each side, borrowed pages are never freed by a program,
frames are never read back from page tables, and all go back when the program ends.

## Evidence

Host tests of `user_heap.rs`: a window used to its last page and no further, single
pages guarded across tables, limits on small, middle and huge machines, and the older
ones unchanged in what they ask. `run heap` in the desktop smoke maps up to the limit
it was told and is refused behind it. The smokes of programs for Linux, Windows and
macOS run in the larger windows.

## Limits

- One call maps 16 MiB at most, so one block of the C and Rust libraries is no larger.
- Nothing is written out to the disk to make room: several programs that each use all
  they may are refused memory once the machine has none left.
- A program has one window. More than 512 MiB needs more of its 1 GiB, or another one.
