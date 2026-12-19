# ADR-0196: A removed function's teardown completes only on the supervisor's proof of removal

Status: Accepted (draft PR; host tests; no QEMU or physical hardware evidence) Amended by ADR-0239: removal now also needs a hot-plug capable slot, a reported link that is down and a native hot-plug grant, and fails closed without them.

## Context

ADR-0194 stops a driver whose function no longer answers at its admitted
address (`FaultKind::FunctionLost`), and ADR-0195 records every init and
teardown step only from the admitted function. Both left the same gap: a
removed function cannot finish teardown. Every readback step refuses with
`FunctionNotAdmitted(Absent)`, so the instance stays in `Stopping` forever,
its vector and resources stay held, and it can never restart. That is
fail-closed, but an all-ones read alone does not show that the device is
gone: a link that is down or a function in reset also reads all ones, and
can still hold state.

## Decision

- `pcie_acs::slot_presence` reads a downstream-facing PCI Express port's
  Slot Status Presence Detect State. It reads Slot Status only where the
  port's type is Root Port, Downstream Port or PCI/PCI-X to PCI Express
  bridge and "Slot implemented" is set, as Linux 6.12 `pcie_cap_has_sltctl`
  with `pcie_downstream_port` does. Encodings (`PCI_EXP_FLAGS_SLOT` 0x0100,
  `PCI_EXP_SLTCTL` 0x18, `PCI_EXP_SLTSTA` 0x1a, `PCI_EXP_SLTSTA_PDS`
  0x0040) agree between Linux 6.12 and QEMU 8.2.2 `pci_regs.h`. Reads only;
  it never writes Slot Control or clears a Slot Status bit.
- `group_audit::function_removal` decides `Removed` only when all of these
  hold, from the supervisor's own reads:
  - the function reads all ones;
  - exactly one non-CardBus bridge has the function's bus as its secondary
    bus (none, or a CardBus bridge, is `NoSlotAbove`; more than one is
    `Unprovable`);
  - that port has a slot whose Presence Detect State is clear (a card is
    `SlotOccupied`, no slot is `NoSlotAbove`, an unreachable or malformed
    port is `Unprovable`);
  - the function still reads all ones after the slot read
    (`FunctionAnswers` otherwise).
- `DriverInstance::confirm_removed` completes the next teardown step only on
  `Removed`, and returns it; anything else is the new
  `LifecycleError::FunctionNotRemoved` and nothing changes. A removed
  function cannot master, interrupt or keep register state, so each
  readback step's condition holds without its registers.
  - The handler step still needs the vector lease released in its own
    ledger first (`VectorStillClaimed` otherwise), as ADR-0187 requires.
  - The DMA step still needs ADR-0156's sealed receipt
    (`DmaStepNeedsEvidence`): removal does not retire the domain, flush the
    unit or return the id.
  - Only in `Stopping`; the order is still the rollback plan's.

## What this proves, and what it does not

- Proves: a teardown step is completed without the function's registers
  only when its slot reports no card and the function does not answer
  before or after that read.
- Does not prove: that the slot's Presence Detect is wired correctly on a
  given board. A function behind a switch that was removed whole has no
  bridge left for its bus, so it is `NoSlotAbove` and stays fail-closed.
  A function on a root bus, or behind a port with no slot, cannot be
  proven removed and its teardown stays open, as before.
- No production caller, and no hot-plug event handling: nothing reads Slot
  Status on an interrupt, and nothing writes Slot Control.
- No QEMU evidence: the smoke machine has no root port with a slot, and
  adding one would change the addresses its existing exact-line checks
  read. Host tests only.

## Evidence

- Host: 380 tests pass. New tests cover `slot_presence` per port type and
  flag; `function_removal` for removed, occupied, answering, root bus, no
  slot, a slot port whose bus is not the function's own, unreachable
  extended configuration, two claiming ports, a CardBus bridge, an address
  outside the bus, and a function that arrives between the two reads; and
  a full teardown of a lost function through `confirm_removed`, with the
  handler and DMA steps refused until their own evidence, then
  `finish_stop` reaching `Stopped`.
- Mutations: dropping either presence read, the secondary-bus match, the
  two-port refusal, the CardBus refusal, any slot outcome, the address
  check, the PDS or slot-implemented test, the phase check, the DMA
  refusal, the vector check, or accepting any non-`Removed` result fails
  the tests.
- Kernel warnings unchanged (353, 289, 287); `make test` rc 0.
