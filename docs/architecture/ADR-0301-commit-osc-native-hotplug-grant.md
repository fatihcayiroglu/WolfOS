# ADR-0301: Commit the `_OSC` request and mint the native hot-plug grant

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0239 made the removal check fail closed. It answers `Removed` only for
a port covered by a `NativeHotplugGrant`, and nothing could create one.
ADR-0300 added the AML reader and the PCI host bridge `_OSC` query, which
reports what firmware would grant but commits nothing.

Under the PCI Firmware Specification, the OS asks with the query flag,
then commits with it clear. Linux 6.12 does the same in
`acpi_pci_osc_control_set` (`refs/linux-v6.12/pci_root.c`). Only the
committed call hands control to the OS.

## Decision

- `pci_osc::commit_osc` runs a bridge's `_OSC` again without the query
  flag. It runs only when the query offered native PCI Express hot-plug
  and the PCI Express capability, with no status bit but the query and
  capabilities-masked bits.
- The commit is accepted only when the answer grants both controls and
  sets no status bit at all. In a committed call, the capabilities-masked
  bit means something requested was refused, so it is not accepted
  either.
- An accepted commit yields a `CommittedOsc` holding the bridge's segment
  and `_CRS` bus range. Its fields are private, and only `commit_osc`
  creates one, so holding one means the commit ran and was granted.
- `NativeHotplugGrant::from_committed_osc` is the kernel's only way to
  make a grant. It exists only outside host tests, and it covers exactly
  that segment and bus range.
- At boot, the host bridges' `_OSC` now runs before the slot report. Each
  `WOLFOS_ACPI_OSC` line adds either `committed=0`, or
  `commit_status=… commit_granted=… committed=0|1`.
- The slot report gives `function_removal` the grant of the one committed
  bridge whose bus range holds the port's bus. If two bridges claim the
  bus, there is no grant. The report prints `hotplug_grant=0|1`.
- The evaluator is ADR-0300's, unchanged:
  - it reads no namespace object;
  - it never touches regions, fields or methods;
  - an `_OSC` that needs any of these gives no answer, so nothing is
    committed.

## Consequences

- On a platform whose firmware grants it, this kernel now owns native
  hot-plug for that host bridge's slots, as Linux does after the same
  call. Firmware stops handling those slots.
- WolfOS does not service hot-plug events yet. It enables no slot
  interrupt and writes no Slot Control. A card plugged in at run time is
  not configured until hot-plug handling exists, and that is the next
  work.
- Before this change, firmware-managed (ACPI) hot-plug also could not
  work under WolfOS. It needs Notify handling and `_EJ0` evaluation, which
  the evaluator refuses. So nothing that worked is lost.
- A platform whose `_OSC` the evaluator cannot run, or whose firmware
  withholds native hot-plug, commits nothing. Its removal check stays
  fail-closed, as before.
- This kernel claims support only for extended configuration space and
  MSI. Firmware that expects more, such as Linux's ASPM and Clock PM
  claims, may withhold control. That also fails closed.

## What QEMU should show (8.2.2, `build_q35_osc_method`)

- **Default q35 machine:** the query withholds native hot-plug (`status=0x11 granted=0x10`). Nothing is committed, every slot reports `hotplug_grant=0`, and nothing is `Removed`.
- **The PCIe ACS smoke's second machine (ACPI bridge hot-plug off):**
  - The query offers both controls. The commit answers `commit_status=0x0 commit_granted=0x11`, so `committed=1`.
  - The QEMU `_OSC` only ORs bits into the first dword, and with the query flag clear nothing is masked.
  - Both slots report `hotplug_grant=1`.
  - The empty slot's bus function is `Removed`. Every condition of ADR-0239 holds there:
    - all ones twice;
    - one root port above, with presence clear, hot-plug capable, link reported and down, and the same on a second read;
    - a grant covering bus 0.

## What this proves, and what it does not

- **Proves on the host:**
  - a commit runs only after a query that offered native hot-plug;
  - a refused, narrowed or unevaluable commit yields no proof;
  - only an accepted commit yields one.
- **Proves in QEMU, once CI passes:** the whole chain from the real DSDT to a removal proof, on emulated hardware, with QEMU's real `_OSC`.
- **Does not prove** hot-plug or hot-unplug while running. Nothing is inserted or removed after boot, and no hot-plug event is handled.
- **Does not prove** any physical machine's `_OSC` or Presence Detect wiring. No physical hardware evidence.
