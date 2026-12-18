# ADR-0180: Guard pages under the #DF IST stacks

Status: Accepted (draft PR; QEMU evidence in CI only, no physical hardware)

## Context

ADR-0138, ADR-0139 and ADR-0145 put a non-present 4 KiB guard page under
every WolfOS kernel stack: the BSP's 128 KiB stack and each AP's boot and
32 KiB working stacks. A kernel stack overflow therefore cannot write past
the stack; it faults, and the #DF that follows runs on the CPU's IST stack.

The #DF IST stacks themselves had no guard. The BSP `DOUBLE_FAULT_STACK`
and each `AP_IST_BANK` slot were plain 20 KiB BSS arrays laid out next to
other kernel data. A #DF handler that recursed, or a fault path that used
more stack than expected, would silently overwrite whatever sat below the
IST, which is the one place a silent corruption is hardest to diagnose.

## Decision

- Each IST stack is now `#[repr(C, align(4096))] { guard: [u8; 4096],
  stack: [u8; 20480] }`. The guard is the page below the stack bottom.
  Const asserts pin the size and alignment.
- `interrupts::guard_bsp_ist` (BSP, after `interrupts::initialize`, before
  the BSP moves to its guarded stack) and `interrupts::guard_ap_ists`
  (before any AP is started) remove those guard pages from the live kernel
  mapping with the same `ap_stack::guard_below_stack` path that ADR-0138
  uses, including its refusals for huge leaves and read-back mismatches.
  The HHDM alias stays mapped and is reported as `hhdm_alias=unguarded`.
- Boot reports:
  `WOLFOS_BSP_IST_GUARD guarded=1 first_refusal=none ist_kib=20 guard_kib=4 hhdm_alias=unguarded`
  and
  `WOLFOS_AP_IST_GUARD slots=N guarded=N refused=0 first_refusal=none ist_kib=20 guard_kib=4 hhdm_alias=unguarded`.
  `scripts/smoke.py` requires both (one CPU, `slots=0`);
  `scripts/topology_smoke.py` requires `slots=3 guarded=3` on four vCPUs.
- Stack bounds checks (`stack_top_check`, the BSP overflow report and the
  AP IST range) use the stack bottom, never the guard.

## Negative smoke

`make bsp-ist-guard-overflow-smoke` (feature `bsp-ist-guard-overflow-smoke`)
overflows the BSP kernel stack as in ADR-0145, which delivers #DF on the
IST. That first handler checks CR2 against the kernel-stack guard, then
sets RSP two words above the IST bottom and pushes. The third push hits
the IST guard; the CPU cannot store the #PF frame there, so it delivers
#DF again on a fresh IST top. The second handler passes only for error 0,
CR2 inside the IST guard, the saved RSP within 16 bytes of the IST bottom
and its own RSP inside the IST stack, and prints
`WOLFOS_BSP_IST_OVERFLOW_OK vector=8 error=0 cr2_ist_guard_offset=0x.. saved_rsp_ist_bottom_offset=0x.. handler_on_fresh_ist=1 double_faults=2`.
Any other path prints `WOLFOS_BSP_IST_OVERFLOW_FAIL reason=..` and halts,
which the checker treats as a failure.

## Limits

- QEMU is emulator evidence, not physical hardware.
- The AP IST guards are proved only by the readback report; there is no
  AP IST overflow smoke yet.
- A second #DF while already on the IST restarts at the IST top and so
  overwrites the first handler's frame; this smoke relies on that and
  abandons the first frame. Production #DF handlers do not return.
