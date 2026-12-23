# ADR-0369: Each program's x87, SSE and AVX registers

## Context

The kernel is built soft-float and never saved the x87, SSE or AVX
registers, so programs that used them shared one set per CPU: a program
could read what the one before it left, and lose its own values when
preempted or moved to another CPU.

## Decision

- **Only what CPUID reports** (`fpu_state::choose`, host-tested): FXSAVE
  with FXSR, SSE and SSE2 (leaf 1 EDX bits 24 to 26); XSAVE when leaf 1
  ECX bit 26 is set and leaf 0xD reports x87 and SSE; AVX (leaf 1 ECX
  bit 28, XCR0 bit 2) only if leaf 0xD sub-leaf 2 places it inside the
  1024-byte area. A CPU without FXSR, SSE and SSE2 keeps the registers
  off (CR0.EM set), so a program that uses them faults instead of seeing
  another's. The BSP chooses before the clock starts and sets CR0, CR4
  and XCR0; each AP sets up the same mode or does not run programs.
- **Per program.** Each program has a 64-byte aligned area, starting in
  the initial state (FCW 0x037F, MXCSR 0x1F80, every register zero, an
  XSAVE header with no component in use). Before every slice its area is
  loaded and after it saved, on the BSP in `step` and on an AP in its
  slice, the area going with the order and coming back with the result
  through the mailbox. The kernel code in between is soft-float.
- **`simd`.** A new built-in program checks its registers start initial
  (exit 3 if not), loads patterns from its pid into XMM0-15, the YMM
  upper halves where AVX is on, MXCSR, FCW and the x87 stack, and checks
  them 96 times across preemption, sleeps and moves (exit 4 if any
  changed).

## Evidence

In QEMU the SMP smoke runs two simd at once on 1, 2, 4, 8 and 16 CPUs
with `-cpu max` (XSAVE with AVX) and on 2 with `-cpu qemu64` (FXSAVE
only); both exit 0 every time, one of them moved from an AP to the BSP
while running. Emulator evidence only.

## Consequences

AVX-512 and other components are not enabled, even where reported.
