# ADR-0355: ELF segments that span pages

## Context

The desktop's bounded ELF launch (ADR-0340, ADR-0344) took at most three
LOAD pages, one page per segment, so a program's code had to fit 4 KiB.
A C runtime with an allocator and formatted output, and any Rust program,
does not.

## Decision

- `plan_bounded_with_budget` plans up to `MAX_BOUNDED_LOAD_PAGES` (30)
  LOAD pages under at most two page tables; the fixed three-page plan
  stays for the boot smoke flavours that use it.
- The launch leases exactly what the plan needs: the page-table frames
  (PML4, PDPT, PD and one or two PTs), then one frame per LOAD page, then
  the stack. It never leases the capacity it does not use.
- Before a program is admitted, `audit_materialized_bounded` checks every
  byte of every materialised page against the file: file bytes copied,
  the BSS tail zeroed, permissions as the segment asks, W^X and NX kept.
- A failed launch returns every frame it took; `user_app::leased(pid)`
  reports what a running program holds, and the desktop prints it at
  spawn so the smoke can check that a program's exit frees the same
  number (`pmm_no_leak`).
- The C SDK's linker script lays text, read-only data, data and BSS on
  page boundaries and asserts that the image fits 29 pages after the
  first.

## Consequences

A program may now be up to about 120 KiB of code and data. `plot`
(user/apps/plot.c) spans four pages and the desktop smoke checks it
leases more than the seven frames a one-page program does. Larger
programs, and stacks and heaps that grow on demand, need a page-fault
path that maps pages lazily; that is not part of this change.
