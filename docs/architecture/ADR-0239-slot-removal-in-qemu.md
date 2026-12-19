# ADR-0239: QEMU evidence for slot presence and the removal check

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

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
    read-only configuration reader (`NotPcie` for a bridge with no PCI
    Express capability).
  - `removal` is `group_audit::function_removal` for device 0, function 0
    on the bridge's secondary bus, the same check
    `DriverInstance::confirm_removed` uses. A bridge whose secondary bus is
    not above its own bus is reported `Unnumbered` and not asked about.
  - Boot diagnostics only: no driver instance is touched and nothing is
    torn down. `slot_written=0` is a fixed text, not a measurement: that
    nothing is written rests on the code, which reads through legacy
    mechanism #1 and the read-only ECAM window only, and on
    `slot_presence`, which reads the flags and the Slot Control/Status
    dword and writes nothing.
- `scripts/pcie_acs_smoke.py` checks those lines on its existing machine
  and boots a second machine with one EDU port and one empty port. The
  first machine and its existing checks are unchanged.

## QEMU's slots (8.2.2, sources under `refs/qemu-v8.2.2/`)

- `rp_realize` (`pcie_root_port.c`) calls `pcie_cap_slot_init`, which sets
  "Slot implemented".
- Presence Detect State is set for a device present at machine creation
  only in `pcie_cap_slot_plug_cb`; `pcie_cap_slot_reset` leaves it alone.
- q35 turns ACPI PCI hotplug for bridges on by default (`ich9.c`,
  `use_acpi_hotplug_bridge = true`). The ICH9 LPC then handles every
  cold-plugged root port's secondary bus, and its
  `acpi_pcihp_device_plug_cb` (`hw/acpi/pcihp.c`, v8.2.2) returns for a
  cold plug without touching the slot. So on a default q35 machine every
  root port's Presence Detect State is clear, with or without a device.
- The first machine therefore expects every slot `Empty` with its device
  `FunctionAnswers`. The second machine passes
  `-global ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off`, so the root
  port's own handler takes the plug: its EDU port must read `Occupied`
  and `FunctionAnswers`, and its empty port `Empty` and `Removed`, each on
  the secondary bus its port line reports.

## What this proves, and what it does not

- Proves, in QEMU: the kernel reads a root port's slot as QEMU reports it,
  and the removal check, through the same reader a driver's teardown uses,
  proves a function gone behind the empty slot and does not call an
  answering function gone, whether its slot reads empty or occupied.
- Does not prove the `SlotOccupied` refusal in QEMU: a function behind an
  occupied slot answers there, so the check returns before it reads the
  slot. That branch is covered by host tests only.
- Records a limit of ADR-0196: Presence Detect is only as trustworthy as
  the platform's hotplug model. Under q35's default ACPI hotplug an
  occupied slot reads empty, so a function behind it that stopped
  answering (a link down, a reset) would be judged `Removed`. Whether
  `function_removal` should refuse such platforms is a reviewer's
  decision; this change does not alter it.
- Does not prove hot removal: nothing is unplugged while the kernel runs.
  A real board's Presence Detect wiring is not covered. No physical
  hardware evidence. No production caller is added.

## Evidence

- Host: the smoke's validator tests cover both machines, each wrong
  presence or removal answer, lost, repeated, extra or malformed lines,
  wrong counts, a secondary bus that is not the port's, two slots on one
  bus, and `main` failing unless both machines boot, exit and report
  their slots.
- QEMU: the PR's CI run (`make pcie-acs-smoke`), once it passes.
