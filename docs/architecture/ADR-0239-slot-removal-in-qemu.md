# ADR-0239: Removal proof fails closed; slot evidence in QEMU

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence). Amends ADR-0196. ADR-0300 and ADR-0301 add the `_OSC` evaluation that can now mint the grant.

## Context

ADR-0196 let a removed function's teardown finish when the supervisor's
own reads showed the function reading all ones and the slot of the port
above it reporting no card. The first QEMU run of this change showed why
that is not enough. On q35's default machine, ACPI PCI hot-plug handles
every cold-plugged root port, and each slot reads empty with its link
down while a device behind it answers. A hot-plug model, in firmware or a
hypervisor, can report a slot empty that is not. If such a function stops
answering (a link fault, a reset), ADR-0196 would have called it removed
and let its teardown steps complete without their registers.

The project owner's decision: an empty-looking slot on a platform whose
reporting is not verified is not proof of physical removal. In doubt the
answer is `Unprovable`, and no DMA or driver resource is released until
the proof is complete. The rule is aimed at hardware in general, not at
QEMU.

## Decision

`group_audit::function_removal` answers `Removed` only when every one of
these holds; anything short of it that does not show the function
answering or the slot occupied is `Unprovable`:

1. The function's whole ID dword reads all ones (ADR-0196).
2. Exactly one bridge has the function's bus as its secondary bus, and
   it is a downstream-facing PCI Express port with a slot (ADR-0196).
3. The slot's Presence Detect State is clear (set is `SlotOccupied`).
4. The slot is Hot-Plug Capable (Slot Capabilities, `PCI_EXP_SLTCAP_HPC`
   0x40 at 0x14). A fixed slot's card does not leave a running system.
5. The port reports Data Link Layer Link Active (Link Capabilities,
   `PCI_EXP_LNKCAP_DLLLARC` 0x00100000 at 0x0c), and the link is down
   (Link Status, `PCI_EXP_LNKSTA_DLLLA` 0x2000 at 0x12). A second,
   independent register must agree that nothing is attached.
6. The caller holds a `NativeHotplugGrant` that covers the port: proof
   that this kernel, not platform firmware, controls native PCI Express
   hot-plug below that host bridge, so the presence and link bits are
   the slot's own. The platform gives that control per host bridge
   (ACPI `_OSC`), so a grant names one segment and one bus range and
   covers only ports on those buses. WolfOS cannot evaluate `_OSC` yet,
   so nothing in the kernel can create a grant. Host tests build one to
   test the rest of the check.
7. After all that, the function still reads all ones, and a second read
   of the port gives exactly the same evidence.

Encodings are from `refs/pci_regs.h` and `refs/linux-v6.12/pci_regs.h`,
which agree.

`DriverInstance::confirm_removed` takes the grant as an argument. With
none, every call is `FunctionNotRemoved(Unprovable)` and the teardown
step stays open. The DMA step still needs ADR-0156's sealed receipt, and
the handler step still needs its vector released first, as before.
Nothing reads or writes Slot Control, and nothing clears a status bit.

`kernel_pci_config::report_slot_removals` runs after the endpoint path
report on every boot with a usable MCFG. For each bridge in segment 0 it
prints one line:
`WOLFOS_PCIE_SLOT bdf=… secondary=… presence=… hot_plug=0|1 link=Active|Inactive|NotReported hotplug_grant=0 removal=… slot_written=0`,
then `WOLFOS_PCIE_SLOTS bridges=… reported=… removed=… slot_written=0`.
It runs the check without a grant, as every caller must today, so it can
never print `Removed`. `slot_written=0` is fixed text. That nothing is
written rests on the code, which reads only, through legacy mechanism #1
and the read-only ECAM window.

## QEMU's slots (8.2.2, sources under `refs/qemu-v8.2.2/`)

These hold for `-M q35`, which QEMU 8.2.2 resolves to `pc-q35-8.2`; the
expectations depend on that machine version's compatibility properties.

- `rp_realize` (`pcie_root_port.c`) calls `pcie_cap_slot_init`, which
  sets "Slot implemented" and, when the slot's `hotplug` property is on
  (its default, `pcie_port.c`), Hot-Plug Capable. Hot-Plug Capable is
  hidden only when ACPI bridge hot-plug is on and the ICH9 LPC's
  `x-keep-pci-slot-hpc` is off (`pc_q35.c`); that property defaults to on
  (`ich9.c`) and is off only for the 6.1 machine type.
- The generic root port's default speed is 16 GT/s, so
  `pcie_cap_fill_slot_lnk` sets Link Active Reporting Capable.
- Presence Detect State and Link Active are set for a device present at
  machine creation only in `pcie_cap_slot_plug_cb`.
- q35 turns ACPI PCI hot-plug for bridges on by default (`ich9.c`,
  `use_acpi_hotplug_bridge`). The ICH9 LPC then handles every cold plug
  behind a root port, and `acpi_pcihp_device_plug_cb` (`pcihp.c`)
  returns without touching the slot or the link.

So `scripts/pcie_acs_smoke.py` expects, on its existing machine, every
slot `presence=Empty hot_plug=1 link=Inactive` with its device answering
(`FunctionAnswers`). That is the case this ADR exists for: every register
of the port says the slot is empty, and it is not. A second machine
passes `-global ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off`, so the
root port's own handler sets both bits. Its EDU port must read `Occupied`
with the link `Active`. Its empty port reads `Empty` with the link
`Inactive`, every hardware condition holds, and the check must still say
`Unprovable` because no grant exists. The first machine's devices and its
ACS, path, ECAM and MCFG checks are unchanged; only its slot lines are new.

## What this proves, and what it does not

- Proves, in QEMU: the kernel reads a root port's slot and link as the
  emulation reports them, and the removal check refuses to call a
  function gone on an empty-looking slot without a native hot-plug grant,
  even when every register agrees.
- Proves on the host: with a grant, each missing hardware condition
  (no Hot-Plug Capable, no link reporting, link up, an unreadable
  register, a port that changes or cannot be read again between reads)
  is `Unprovable`, a grant for another segment or bus range is no
  grant, and only the full set is `Removed`.
- Does not provide a way to obtain the grant. A removed function's
  teardown stays open, as it did before ADR-0196, until WolfOS can
  evaluate the platform's `_OSC` grant or another verified source.
- Does not prove hot removal or a real board's Presence Detect wiring.
  No physical hardware evidence. No production caller is added.

## Evidence

- Host: `driver-security-tests`, including the new negative tests in
  `group_audit` and `driver_lifecycle`, and the smoke's validator tests
  for both machines.
- QEMU: the PR's CI run (`make pcie-acs-smoke`), once it passes.
