# ADR-0197: The admitted identity is checked before and after every step read

Status: Accepted (draft PR; host tests; no QEMU or physical hardware evidence)

## Context

ADR-0195 checks, before each init and teardown readback, that the function at
the admitted address still has the admitted identity. It named the gap it
left: a function replaced between that identity read and the step's own
read would have its registers taken as the admitted function's.

## Decision

- `DriverInstance::read_admitted` runs a step's own read between two
  ADR-0194 identity checks against the epoch's admitted identity, and
  returns the read's result only when both find the admitted function.
- All six readbacks use it: `confirm_interrupts_masked`,
  `confirm_device_quiesced`, `confirm_registers` (around
  `verify_registers`, so around its MMIO reads too), `confirm_handler_removed`,
  `confirm_bus_master_enabled` and `confirm_bus_master_disabled`.
- Either check failing is `FunctionNotAdmitted(Absent | Changed)`, and
  nothing is recorded. The first check still comes before any register of
  the function is read, so a replacement's BAR is never read.

## What this proves, and what it does not

- Proves: a step is recorded only when the admitted identity was read both
  immediately before and immediately after the step's own read.
- Does not prove: that the device did not leave and come back with the
  same identity tuple during the read, or that it is the same physical part.
  Configuration reads are not atomic with each other; bracketing narrows
  the window to a same-identity swap.
- No production caller. Host tests only.

## Evidence

- Host: 381 tests pass. A new test replaces the admitted function after the
  first identity check, so the step's own read sees the admitted function's
  registers; every init and teardown readback refuses with
  `FunctionNotAdmitted(Changed)` and leaves its step open, and the instance
  still reaches `Stopped` through the normal readbacks. A replacement with
  memory decoding on has no BAR read.
- Mutations: removing either check in `read_admitted`, or bypassing it at
  any one of the six call sites, fails the tests.
- Kernel warnings unchanged (353, 289, 287); `make test` rc 0.
