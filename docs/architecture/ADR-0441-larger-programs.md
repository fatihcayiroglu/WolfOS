# ADR-0441: Larger programs

## Context

A program's code and data took at most 29 pages, 116 KiB. The kernel's launch
code allowed 30, bounded by its lists of pages on the 128 KiB boot stack.

## Decision

- Code and data may take 62 pages, 248 KiB. More memory comes from the heap
  (ADR-0438). The linker script refuses a larger program when it is built and
  the kernel when it is started.
- The launch code's largest stack frame did not grow. The plan, the lists of
  pages to fill and the lists to audit are in functions of their own, a leaf
  takes 16 bytes instead of 32, and pages are inspected again instead of
  keeping what the first inspection found.
- Every check a launch made before is still made, in the same order.

## Evidence

The launch host tests run at the new limit. `disktest`, of more than 38 pages,
runs in `make desktop-session-smoke`. The kernel stack check keeps every frame
under 32 KiB; the frames of a launch, one inside the other, take about 14 KiB
more than before.

## Limits

126 pages were tried and needed too much of the boot stack.
