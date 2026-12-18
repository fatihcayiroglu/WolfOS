# ADR-0139: A real AP stack overflow into its guard page

## Status

Accepted. QEMU TCG only (`make ap-stack-guard-overflow-smoke`, four
vCPUs); the CI run of this branch is the evidence. Not physical
hardware.

## Context

ADR-0138 removes a guard page under every AP stack and reads the page
tables back, but a readback is software checking software. The claim
that matters is that the CPU itself refuses the overflow and that the
fault is survivable enough to be seen.

## Decision

- New feature `ap-stack-guard-overflow-smoke`. Before starting APs the
  BSP picks the first AP. After that AP has published all its normal
  boot work (`AP_DONE`), it sets RSP 16 bytes above its stack bottom
  and pushes in a loop. The third push targets the non-present guard.
- The CPU cannot push the #PF frame onto the guard either, so it raises
  #DF, which the AP's IDT sends to its own IST stack. Under this feature
  the AP #DF handler records CR2, the saved RSP, its own RSP and the
  error code into atomics once, then halts that CPU.
- The BSP waits (bounded) and passes only if there was exactly one #DF,
  CR2 lies inside that AP's guard page, the saved RSP is at most 16
  bytes above the stack bottom, the handler ran inside that AP's IST
  range and the error code is 0. It prints
  `WOLFOS_AP_STACK_OVERFLOW_OK cpu=N vector=8 error=0 cr2_guard_offset=… saved_rsp_bottom_offset=… handler_on_ist=1`
  and exits QEMU; anything else prints a reason and hangs to timeout.
- The validator also requires the ADR-0138 guard line with 3 of 3
  guarded and no other failure or BSP exception lines.

## Consequences

- QEMU shows a real overflow stopped at the guard, with the fault taken
  on the overflowing AP's own IST stack and nothing written below the
  stack bottom through the kernel-image mapping.
- The overflowing AP is halted; recovery or restarting that CPU is not
  attempted. The BSP's own stack and the HHDM alias stay unguarded.
