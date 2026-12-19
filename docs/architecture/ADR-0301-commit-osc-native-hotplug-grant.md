# ADR-0301: Commit the `_OSC` request and mint the native hot-plug grant

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence). Slot servicing: ADR-0302.

## Context

ADR-0239 made the removal check fail closed. It answers `Removed` only for
a port covered by a `NativeHotplugGrant`, and nothing could create one.
ADR-0300 added the AML reader and the PCI host bridge `_OSC` query, which
reports what firmware would grant but commits nothing.

Under the PCI Firmware Specification, the OS asks with the query flag,
then commits with it clear. Linux 6.12 does the same in
`acpi_pci_osc_control_set` (`refs/linux-v6.12/pci_root.c`). Only the
committed call hands control to the OS. Linux asks for native hot-plug
only when its own hot-plug driver (pciehp) is built in, and asks for no
control at all unless it can also claim ASPM and Clock PM support
(`calculate_control`, `ACPI_PCIE_REQ_SUPPORT`). WolfOS has no hot-plug
driver yet, so taking the grant now is a different choice from Linux's,
made on purpose and set out below.

## Decision

- `pci_osc::osc_handshake` queries a bridge's `_OSC` and runs it again
  without the query flag only when the query offered native PCI Express
  hot-plug and the PCI Express capability, with no status bit but the
  query and capabilities-masked bits. Query and commit happen in that one
  function, with the bridge's own segment and range, so no caller can
  commit without querying or attach another range to the proof.
- The commit is accepted only when the answer grants both controls and
  sets no status bit at all. In a committed call, the capabilities-masked
  bit means something requested was refused, so it is not accepted
  either.
- An accepted commit yields a `CommittedOsc` holding the bridge's segment
  and `_CRS` bus range. Its fields are private, and only `osc_handshake`
  creates one, so holding one means the query and the commit ran and
  both controls were granted.
- `NativeHotplugGrant::from_committed_osc` is the kernel's only way to
  make a grant. It exists only outside host tests, and it covers exactly
  that segment and bus range.
- At boot, the host bridges' `_OSC` now runs before the slot report. Each
  `WOLFOS_ACPI_OSC` line adds either `committed=0`, or
  `commit_status=… commit_granted=… committed=0|1`.
- `pci_osc::grant_covering` gives the slot report a grant only when every
  host bridge's segment and range is known and exactly one bridge, of
  all of them, committed or not, claims the port's bus, and that bridge's
  `_OSC` was committed. A bridge whose `_CRS` is a method leaves its range
  unknown, so then no port gets a grant. The report prints
  `hotplug_grant=0|1`.
- The evaluator is ADR-0300's, unchanged:
  - it reads no namespace object;
  - it never touches regions, fields or methods;
  - an `_OSC` that needs any of these gives no answer, so nothing is
    committed.

## Consequences, and what the grant does not do yet

- What a commit can change in practice: the evaluator refuses every store
  outside the method's own buffers (ADR-0300). So a commit succeeds only
  on an `_OSC` with no side effects, like QEMU's, and such firmware cannot
  record that control was handed over. Its behaviour does not change.
  The grant is the firmware's answer, taken at its word. Most real
  firmware's `_OSC` stores the granted bits in global names. That `_OSC`
  is refused, nothing is committed, and the removal check stays
  fail-closed, as before.
- Duties the grant carries, which WolfOS does not meet yet. Under the
  PCI Firmware Specification, an OS granted native hot-plug tracks and
  services the hot-plug slots and their interrupts. An OS granted the PCI
  Express capability owns those registers, including saving and
  restoring them across power transitions. Today WolfOS:
  - enables no slot interrupt;
  - writes no Slot Control;
  - handles no hot-plug event;
  - has no sleep state that would need the save and restore.

  A card inserted at run time is not configured until hot-plug handling
  exists. That handling is the next work, and it is what the owner's
  second priority (real hot-plug and hot-unplug) asks for.
- Firmware-managed (ACPI) hot-plug could not work under WolfOS before
  this change either. It needs Notify handling and `_EJ0` evaluation,
  which the evaluator refuses. So nothing that worked is lost.
- AER, PME, DPC and LTR control are not requested, so firmware keeps
  them.
- This kernel claims support only for extended configuration space and
  MSI. Firmware that expects more, such as Linux's ASPM and Clock PM
  claims, may withhold control. That also fails closed.
- If WolfOS ever runs `_OSC` again, at resume or from a hot-plug driver,
  it must ask again for the controls it already holds.
- Taking the grant before the hot-plug driver exists is a decision the
  owner can reverse. The commit can be gated off with no other change,
  and the removal check then fails closed everywhere again.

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
  - a commit that sets any status bit, grants only one control or
    cannot be evaluated yields no proof;
  - only an accepted commit yields one, carrying its bridge's segment
    and range;
  - a grant covers a bus only under one known, committed bridge, and
    never when a range is unknown or two bridges claim the bus.
- **Proves in QEMU, once CI passes:** the whole chain from the real DSDT to a removal proof, on emulated hardware, with QEMU's real `_OSC`.
- **Does not prove** hot-plug or hot-unplug while running. Nothing is inserted or removed after boot, and no hot-plug event is handled.
- **Does not prove** any physical machine's `_OSC` or Presence Detect wiring. No physical hardware evidence.
