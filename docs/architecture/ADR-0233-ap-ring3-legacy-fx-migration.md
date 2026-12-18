# ADR-0233: Legacy x87/SSE state across a real user timer migration

## Context

ADR-0232 proves actual local xAPIC IRQ-triggered transfer of an integer
CPL3 context to the other secondary CPU. It is incomplete for code using
floating point or SIMD. The next isolated gate adds the architectural
legacy FX state without changing the previous acceptance criteria.

## Decision

Add `ap-ring3-fx-migration-smoke`, independently linked guests and the
same private-root/timer handoff. Each AP checks CPUID FPU/FXSR/SSE/SSE2,
enables local CR0.MP/NE, clears CR0.EM/TS and enables CR4.OSFXSR and
OSXMMEXCPT. Reject a pre-existing OSXSAVE configuration rather than
silently truncating it. Save the local kernel's pre-guest FXSAVE64
image into its indexed pinned bank. Only selected fixture APs change
these controls; the normal kernel and previous modes do not.

Each ELF uses FNINIT, its own x87 control word/MXCSR, eight distinct
normal ext80 stack values, and sixteen distinct full 128-bit XMM
values. All data is linked into the known audited ELF data page. The
first setup INT80 is still only a timer-arm syscall. The assembly
entry zeroes and aligns a 512-byte scratch under the exact local
RSP0 integer frame, executes FXSAVE64 before Rust, and passes that
scratch explicitly. The setup return restores its unchanged image.
The hardware IRQ captures and validates every expected x87 and XMM
register including both 64-bit XMM halves, FCW, FSW, abridged FTW,
MXCSR and its supported mask.

The source publishes a by-value FX image in an indexed bank before
the existing CR3 departure acknowledgement. Both private roots must
detach without any destination FX restore. Each peer's one-use
claim transfers the matching validated image into the destination's
local scratch; clear/read back the consumed transfer slot. Assembly
FXRSTOR64 restores the incoming scratch, zeroes it, restores the
original GPR frame and IRETQs without entering Rust in between. No
source kernel stack pointer is transferred.

At the terminal actual CPL3 syscall on the other AP, FXSAVE64 must
again report all expected values, matching a signature independently
computed over meaningful architectural fields by the host validator.
Restore that AP's genuine pre-guest kernel FX image, resave and
compare control/status, tags, occupied logical x87 registers and
all XMM bytes; clear/read back terminal scratch. Publish DONE only
after terminal root departure, FX checks and local baseline restore.
The previous zero-active and live-root reclaim refusals, mapping
audit, 14-page scrub/reap, PMM balance and double-free check remain
mandatory.

## Acceptance

- Separate P0 smoke at 3 and 4 vCPUs; both earlier timer source and
  destination proofs are mandatory. Exact per-process known host
  signature over FCW/FSW/FTW, MXCSR, eight 80-bit values and sixteen
  128-bit values, as well as distinct captures and equal terminal
  state, transfer-slot scrub and local baseline verification.
- Reject missing, forged, aliased, malformed or reordered evidence;
  keep ADR-0230, ADR-0231 and ADR-0232 independent and green.
- QEMU 8.2.2 and 10.0.13 are local development validation targets.

## Limits

Legacy FXSAVE/FXRSTOR only, no XSAVE/XSTATE/AVX/AVX-512, TLS/FS/GS,
debug state, FIP/FDP/FOP conformance, arbitrary program or periodic
load balancing. The meaningful signatures deliberately exclude
reserved/padding bytes, instruction/data pointers and opcode,
and the MXCSR capability mask (which is separately checked).
Scrub refers to the named transfer bank slot and interrupt scratch,
not every compiler-created temporary or all pinned kernel stacks.
The AP controls remain enabled for the isolated parked APs. It is
still a trusted two-guest QEMU fixture, not a production scheduler
or proof on physical machines.
