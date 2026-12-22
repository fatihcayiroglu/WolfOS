# ADR-0350: Memory a desktop program maps at run time

## Context

A desktop program had its text page, one data page and one stack page,
all fixed at launch (ADR-0340). Nothing could grow: no buffers for a
window's pixels, no heap for a C or Rust runtime.

## Decision

- Each process gets a heap window: one page table (2 MiB) at page
  directory entry 8 of the 1 GiB its image lives in, hung from the
  image's own page directory only if that entry is free. The launch
  transaction, the image's mappings, the stack and the kernel half stay
  as ADR-0340 audited them.
- Calls 40 to 42: MEM_MAP(count, prot), MEM_UNMAP(addr, count) and
  MEM_PROTECT(addr, count, prot). They are requests the desktop answers
  between slices (ADR-0343), so the tables change only while the
  process is not running and its next CR3 load flushes its translations
  (PCID off, user leaves not global); no shootdown is needed.
- Pages are fresh zeroed PMM frames, user and never executable (NX);
  writable only with PROT_WRITE, so W^X holds. A region keeps an unmapped
  guard page on each side. 32 pages a call and 64 a process; a call that
  runs out of frames undoes its own pages.
- The frames are recorded per process, not read back from the tables.
  The kernel's copies (`user_copy`) accept the heap's table and pages as
  the process's own, with the same PRESENT, USER and WRITE checks.
- When a process ends, after its address space is retired and before its
  launch frames are reclaimed, every heap page and the table go back and
  the directory entry is cleared (`WOLFOS_APP_HEAP_FREED`).
- `heap` (user/apps/heap.S) maps, protects and unmaps pages, checks the
  guard page and the limits, and checks that a READ into a read-only page
  is refused with -EFAULT. The desktop session smoke runs it.

## Consequences

Programs can have up to 256 KiB at run time with no new way into kernel
memory. Larger and multi-page ELF segments still need the launch
transaction to stage more than one page per segment, a separate step.
