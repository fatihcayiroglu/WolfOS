# ADR-0195: Init and teardown steps are recorded only from the admitted function

Status: Accepted (draft PR; host tests; no physical hardware)

## Context

ADR-0185, ADR-0186, ADR-0189 and ADR-0192 record the bus-master,
interrupt-mask, quiesce, handler and registers steps from the supervisor's
own reads of the function at the admitted address. ADR-0194 noted the gap
it left: if another function answers at that address, those reads see the
replacement. A replacement with bus mastering off would let the teardown
move past the bus-master step, and the DMA domain could then be released
while the admitted device's state was never read.

## Decision

- Every step readback (`confirm_interrupts_masked`, `confirm_device_quiesced`,
  `confirm_registers`, `confirm_handler_removed`, `confirm_bus_master_enabled`,
  `confirm_bus_master_disabled`) first runs ADR-0194's `function_presence`
  against the identity this epoch was admitted for.
- Anything but `Present` is the new `LifecycleError::FunctionNotAdmitted`
  (`Absent` or `Changed`). Nothing is recorded, and the step's own read is
  not made (for the registers step: no MMIO read).
- The order and phase checks, and the registers step's window checks, still
  come first and still make no read.
- An absent function at the admitted address now refuses with
  `FunctionNotAdmitted(Absent)` instead of each reader's `...Unreadable`.
  The readers keep their own refusals for a present function whose
  registers read inconsistently or as all ones.

## What this proves, and what it does not

- Proves: a step is recorded only from a function that answered with the
  admitted identity tuple immediately before the step's read.
- Does not prove: that the identity did not change between the identity
  read and the step's read (a small window; the step's reader also refuses
  an all-ones read), or that it is the same physical part.
- A removed function still cannot finish teardown: fail-closed, as ADR-0194
  says.
- No production caller.

## Evidence

- Host: 374 tests pass. A new test shows that a replacement at the admitted
  address that reads masked, quiesced, configured and bus-master off records
  no init step and does not move the teardown past the bus-master step, and
  that no register of the replacement is read. Existing tests that read a
  sibling or foreign address now expect `FunctionNotAdmitted(Absent)`.
- Mutations: removing any one of the six checks, or accepting `Changed` or
  `Absent`, fails the tests.
- Kernel warnings unchanged (353, 289, 287); `make test` rc 0. No QEMU
  change: the smoke has no lifecycle instance, and ADR-0194's smoke line
  already shows the presence reads on QEMU.
