# ADR-0231: Transfer of saved CPL3 contexts between secondary CPUs

## Context

ADR-0230 demonstrates two simultaneous private address spaces on secondary
CPUs, with permanently fixed execution placement. Before implementing
timer-driven user scheduling, prove that a genuine privilege-transition
frame is transferable without moving a kernel call chain, aliasing the
source AP's interrupt stack, or freeing a suspended process.

## Decision

Add a separate `ap-ring3-context-migration-smoke` mode. Two independently
linked ELF64 guests enter CPL3 on different APs, with disjoint private
roots and identical virtual addresses. Each makes a distinct data write,
pushes a per-process marker on the user stack, sets all fifteen GPRs to
distinct known values and sets CF. Its first INT80 enters its source AP's
own TSS.RSP0 stack. The assembly saves GPRs before entering Rust, validates
the exact local frame address/ownership, user selectors, RIP, RSP, RFLAGS,
GPR values and user data/stack, and publishes an immutable by-value
architectural frame. Both private roots are live at the first barrier.

Each source executes MOV CR3 to the boot root before publishing its
departure. A BSP gate observes both departures, no active roots, no
destination claims, no process exits and all fourteen PMM frames still
pinned. The actual retirement predicate must refuse release in this
suspension gap. Only then can each destination claim its peer once,
validate the saved frame including its own selectors, install that peer's
root, and overwrite its own interrupted user's return frame. The original
assembly return IRETQs on the destination AP's local RSP0 stack. No source
AP stack pointer or kernel call chain is transferred.

The next (terminal) actual user INT80 must arrive on the opposite AP
with the expected RIP, all fifteen GPRs, RSP and flags unchanged, the
same private CR3 and stack marker, and the second data sentinel written.
Require exact two-way claims and arrivals, hold one peer still active to
exercise another negative reclamation gate, then audit, scrub, release
and double-free-check all fourteen frames after both local CR3 departures.

## Acceptance and boundaries

- Mandatory P0 QEMU smoke at 3 and 4 vCPUs, plus host validator tests for
  missing/duplicate/reordered evidence, wrong source/destination, aliasing,
  incorrect registers and flags, failed retirement gates, and failure code.
- Keep ADR-0230 and legacy AP modes as separate tests.
- Trusted fixed IF=0 fixtures, a single syscall-driven exchange, no PCID,
  no user-global PTEs, permanently pinned canary stacks. The fixture
  verifies architectural integer registers only; it does not preserve or
  claim arbitrary x87/SIMD/XSAVE, FS/GS/TLS, debug registers, or user IF=1.
- No general production scheduler or untrusted arbitrary ELF execution,
  no timer-triggered migration, no dynamic scheduling policy and no
  physical-machine validation. Those require separate acceptance.
