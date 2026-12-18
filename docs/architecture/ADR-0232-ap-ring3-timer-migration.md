# ADR-0232: Genuine local timer-triggered CPL3 migration across APs

## Context

ADR-0231 proves one syscall-driven two-way migration using a real saved
integer context, with IF=0. It does not demonstrate capturing a running
user process asynchronously. The next isolated gate holds the same
ownership and retirement contracts while introducing a real local IRQ.

## Decision

Add the separate `ap-ring3-timer-migration-smoke` feature. Before releasing
APs or staging private roots, BSP maps one supervisor-only, writable,
NX, uncached xAPIC page in an unused kernel-half VA. The physical base
comes from the enabled BSP xAPIC MSR and must not overlap managed RAM.
The existing kernel graft preserves that supervisor-only mapping; its
table allocations are outside the fourteen-frame user lease. The mapping
remains pinned until VM exit.

The two independently linked, trusted ELF guests set a unique marker,
all fifteen GPRs, a user stack word and CF. Their setup INT80s only
program the local one-shot xAPIC timer and authorize IF=1 in the
otherwise unchanged return frame. No context publication, detachment
or migration occurs in that syscall. Each ELF then runs its linked
PAUSE/CMP/JE loop without another syscall or voluntary yield.

The timer IDT vector has its own 15-GPR assembly entry and vector
provenance tag. Validate local APIC identity, actual ISR bit, one-shot
LVT, exhausted current count, the exact source RSP0 and captured CPL3
frame. Stop/mask the timer and EOI that local ISR exactly once; read
back cleared ISR and stopped timer before publishing the interrupt
context. Reject any unexpected spurious interrupt without EOI.

Only the two IRQ captures can dispatch the existing migration protocol.
Both sources depart to boot CR3; the BSP again refuses reclamation
in the zero-active suspended gap. Each destination claims the peer
once, loads its private CR3, releases its private spin byte and
IRETQs from its own RSP0 stack. The actual terminal INT80 on the
opposite AP verifies the GPRs, RIP/RSP, CF/IF, stack word, and second
data sentinel. Hold one live root and refuse reclaim again, then
audit, scrub and release exactly fourteen frames after both terminal
CR3 departures.

The only permitted capture RFLAGS are the known spin-loop states
(IF=1, 0x203 or 0x246 depending on instruction; JE requires 0x246),
optionally with RF set. QEMU 10.0.13 has been observed saving 0x10246
in this asynchronous case, whereas QEMU 8.2.2 saves 0x246. Clear only
the RF bit before the destination IRET; reject other bits. Log both
raw and resumed flags. The terminal frame must be exactly 0x203.

## Acceptance

- P0 runs independent 3- and 4-vCPU QEMU boots. Require two arming
  syscalls, two local hardware timer ISR/EOIs, two IRQ-driven migrations,
  zero voluntary migrations, both destination CPUs, and three traps
  per process (setup, IRQ, terminal).
- Validate linked spin RIP, GPR count, raw/resumed/terminal flags,
  source/destination identity, private root, RSP0, user stack/RSP,
  exact chronology and both retirement refusals.
- Add negative evidence parser tests for forged timer/EOI counts,
  non-spin RIP, RF misuse, wrong ownership, duplicate/missing rows,
  incorrect retirement and failure exit. Preserve ADR-0230 and
  ADR-0231 as distinct smoke gates.

## Boundaries

This is a one-shot, two-guest exchange on emulated x86-64, not a
production scheduler, periodic load balancing, general untrusted ELF
loader, full extended-state (FX/XSAVE, TLS/FS/GS, debug-state) transfer,
generic TLB shootdown or physical-machine validation. Isolated LVTs
are masked and stopped on the involved APs, which park until QEMU
exit. No physical device driver or runtime interrupt routing claim.
