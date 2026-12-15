# ADR-0183: Prove the AP #DF IST guard pages in QEMU

Status: Accepted (draft PR; QEMU smoke in CI; no physical hardware)

## Context

ADR-0180 put a 4 KiB guard page under every #DF IST stack and unmapped
it: the BSP's before it switches stacks, and each AP's before the AP is
started. The BSP side has a negative proof (`bsp-ist-guard-overflow-smoke`:
the #DF handler pushes into its IST guard and takes #DF again). The AP
side had only the boot report (`WOLFOS_AP_IST_GUARD slots=3 guarded=3`),
which reads the page tables back but never has an AP actually touch its
IST guard.

## Decision

- New QEMU-only feature `ap-ist-guard-overflow-smoke`, built on
  `ap-stack-guard-overflow-smoke` (ADR-0139). The chosen AP still runs its
  boot stack into its guard page, which delivers the first #DF on that AP's
  IST. The AP #DF handler records that fault as before, then moves RSP to
  16 bytes above its own IST bottom and pushes. The third push targets the
  non-present IST guard; the CPU cannot store the #PF frame there, so it
  delivers #DF again on a fresh IST top.
- The AP handler only records (it never uses the BSP's serial logger). The
  first and second faults are stored before the fault count is raised, so
  the BSP never reads a count without its fields.
- The BSP waits for exactly two #DFs and checks: the first as in ADR-0139
  (CR2 in the boot-stack guard, saved RSP at the stack bottom, handler on
  the IST); the second has CR2 inside that AP's IST guard, a saved RSP at
  most two pushes above the IST bottom, error code 0, and a handler RSP in
  the top page of the IST stack. It then prints
  `WOLFOS_AP_IST_OVERFLOW_OK cpu=N vector=8 error=0 cr2_ist_guard_offset=..
  saved_rsp_ist_bottom_offset=.. handler_on_fresh_ist=1 double_faults=2`
  and exits QEMU. Any other outcome prints `WOLFOS_AP_STACK_OVERFLOW_FAIL`.
- `scripts/ap_ist_overflow_smoke.py` runs four vCPUs and requires both AP
  guard reports with all three slots guarded, exactly one OK line from an
  AP (never CPU 0) after the IST guard report, and none of the plain AP
  stack overflow report, failure, panic or BSP #DF lines.
- The default build and the plain AP stack overflow smoke are unchanged
  (the second-fault path is compiled only into the new feature).

## Consequences

- With ADR-0138/0139/0145/0180 every kernel stack the boot path uses (BSP
  and AP kernel stacks, BSP and AP #DF IST stacks) has a guard page with a
  real overflow proof in QEMU.
- Emulator evidence only, not physical hardware. The HHDM alias of each
  stack stays mapped (`hhdm_alias=unguarded`), as before.

## Evidence

- Host: `make test` rc 0 (checker tests, 22 negative cases); checker
  mutations caught. Kernel builds at warning baselines (default 353,
  ap-stack-guard-overflow-smoke 287, ap-ist-guard-overflow-smoke 287).
- QEMU: CI only (no local QEMU here).
