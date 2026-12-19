# ADR-0239: QEMU evidence for slot presence and the removal check

Status: Accepted (draft PR; host tests; QEMU evidence from the PR's CI run; no physical hardware evidence)

## Context

ADR-0196 lets a removed function's teardown finish only when the
supervisor's own reads prove it gone: the function reads all ones, the one
port whose secondary bus is the function's bus has a slot whose Presence
Detect State is clear, and the function still reads all ones after that.
Its evidence was host tests only. The ADR noted that the smoke machine had
no root port with a slot. That is no longer true: the PCIe ACS smoke
(ADR-0130) boots three `pcie-root-port` devices, and QEMU gives each of
them a slot. Adding an empty port to that machine would change the exact
port and path counts its existing checks read.

## Decision

- `kernel_pci_config::report_slot_removals` runs after the endpoint path
  report on every boot with a usable MCFG. For each bridge in segment 0 it
  prints one line:
  `WOLFOS_PCIE_SLOT bdf=… secondary=… presence=… removal=… slot_written=0`,
  then `WOLFOS_PCIE_SLOTS bridges=… reported=… removed=… slot_written=0`.
  - `presence` is `pcie_acs::slot_presence` through the kernel's own
    read-only configuration reader.
  - `removal` is `group_audit::function_removal` for device 0, function 0
    on the bridge's secondary bus, the same check
    `DriverInstance::confirm_removed` uses. A bridge whose secondary bus is
    not above its own bus is reported `Unnumbered` and not asked about.
  - Boot diagnostics only: no driver instance is touched, nothing is torn
    down, and nothing writes Slot Control or Slot Status.
- `scripts/pcie_acs_smoke.py` checks those lines on its existing machine
  (every slot `Occupied`, every device `FunctionAnswers`) and boots a
  second machine with one EDU port and one empty port. There the empty
  slot must read `Empty` and its bus's function `Removed`, the occupied
  one `Occupied` and `FunctionAnswers`, each on the secondary bus its port
  line reports. The first machine and its existing checks are unchanged.
- The expected values come from QEMU 8.2.2 `hw/pci/pcie.c` (saved under
  `refs/qemu-v8.2.2/`): `pcie_root_port_realize` calls
  `pcie_cap_slot_init`, which sets "Slot implemented"; a device present at
  machine creation sets Presence Detect State in `pcie_cap_slot_plug_cb`;
  `pcie_cap_slot_reset` does not touch that bit, so an empty port's stays
  clear.

## What this proves, and what it does not

- Proves, in QEMU: the kernel reads a root port's slot as empty or
  occupied as the emulation reports it, and the removal check, through the
  same reader a driver's teardown uses, proves a function gone only behind
  the empty slot.
- Does not prove: hot removal. Nothing is unplugged while the kernel runs;
  the empty port never held a device. A real board's Presence Detect
  wiring is not covered. No physical hardware evidence.
- No production caller is added: `confirm_removed` still has none.

## Evidence

- Host: the smoke's validator tests cover both machines, each wrong
  presence or removal answer, a written register, lost, repeated or extra
  lines, wrong counts and a secondary bus that is not the port's.
- QEMU: the PR's CI run (`make pcie-acs-smoke`).
