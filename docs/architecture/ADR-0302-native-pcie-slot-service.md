# ADR-0302: Native PCI Express slot service

Status: Accepted (merged in #609; QEMU and host evidence; no physical hardware evidence). Ownership gate and full bus range: ADR-0310.

## Context

ADR-0301 commits a host bridge's `_OSC` and, when firmware grants native
PCI Express hot-plug, mints the grant the removal check needs
(ADR-0239). It also recorded what that commitment leaves undone: once
the OS owns hot-plug, firmware no longer services the slots, so the OS
must. Until now nothing in WolfOS did.

Linux 6.12's pciehp (`drivers/pci/hotplug/pciehp_ctrl.c`,
`pciehp_hpc.c`, saved in `refs/linux-v6.12` with their SHA-256 sums)
services a slot like this:

- An attention-button press starts a five-second window (`5 * HZ`). A
  second press inside it cancels the request. The power indicator
  blinks while the window is open.
- When the window ends, an off slot is powered on, or an on slot is
  powered off.
- A Slot Control write is a command. Unless Slot Capabilities says
  No Command Completed Support, the port sets Command Completed when it
  is done. pciehp waits up to 1000 ms for it outside poll mode, and
  clears it by writing one.

Register encodings are those of `include/uapi/linux/pci_regs.h`
(`refs/linux-v6.12/pci_regs.h`):

- Slot Capabilities at 0x14: ABP 0x1, PCP 0x2, PIP 0x10, HPC 0x40,
  NCCS 0x40000.
- Slot Control at 0x18: PIC 0x300 (on 0x100, blink 0x200, off 0x300),
  PCC 0x400 (set is off).
- Slot Status at 0x1a: ABP 0x1, PFD 0x2, PDC 0x8, CC 0x10, PDS 0x40,
  DLLSC 0x100. Every event bit is write-one-to-clear.

QEMU v8.2.2's `hw/pci/pcie.c` (`refs/qemu-v8.2.2/pcie.c`) behaves as
follows:

- A root port has a power controller by default. An empty slot comes
  out of reset powered off.
- `device_add` sets Presence Detect State and raises Presence Detect
  Changed together with an attention-button press. The device stays
  unpowered until the guest powers the slot.
- `device_del` on a powered slot only presses the button. QEMU detaches
  the device when the guest turns the power controller and the power
  indicator off with a card present, and then clears presence and the
  link.
- A Slot Status write that would clear an event bit that was not set
  is undone.

## Decision

`driver_security::pcie_hotplug` is a slot service with no I/O of its
own: a `Slot` driven through a `SlotPort` (the slot register dword) and
a `SlotProbe` (the functions below).

- **Which slots.** A slot is serviced only if Slot Capabilities reports
  Hot-Plug Capable, a power controller and an attention button. Without
  a power controller the OS cannot make a slot safe. Without a button
  nobody can ask for a change.
- **Starting state.** Nothing is written at start. A slot that is
  powered with presence set is `On`; anything else waits for a press.
- **Events.** Each step reads the dword once, clears exactly the event
  bits it read set, and acts on them:
  - A press opens the five-second window and blinks the power
    indicator. A second press cancels.
  - On an off slot, pulling the card during the window abandons the
    request.
  - Presence alone never powers a slot; only a press does.
- **Power-on.** When the window ends with a card present, the service
  writes the power controller on and the indicator on. It then waits up
  to 1000 ms for the port to report its link up and for function 0
  below to answer with a well-formed ID; a retry status, all ones,
  vendor 0 or 0xffff are not answers. If nothing answers, the slot is
  powered off again (`AddFailed`). No driver is bound and nothing is
  mapped: `Added` reports the ID only.
- **Power-off.** When the window ends on an on slot, the service powers
  off only if `SlotProbe::quiet` holds, otherwise it reports
  `RemoveRefused` and leaves the slot on. In the kernel,
  `group_audit::slot_functions_quiet` holds only when every function of
  device 0 below that answers reads Bus Master Enable clear, then
  Transactions Pending clear or absent, then Bus Master Enable clear
  again. Any unreadable or malformed answer refuses. Interrupt sources
  are not required off, since a powered-off slot raises none.
- **Removal proof.** After power-off, `Removed` comes only from the
  removal check of ADR-0239 under the slot's grant. Without that proof
  the slot is reported `PoweredOff` and is watched until presence goes
  and the proof holds. Presence lost while powered (surprise removal)
  powers the slot off and still needs the same proof.
- **Fail closed.**
  - A command not completed within 1000 ms stops the slot.
  - So does an all-ones register read.
  - A power fault powers the slot off and stops it.
  - A stopped slot is never written again.
- **What is written.** Only Slot Control's power controller and power
  indicator fields; every other Slot Control bit is written back as it
  was read. Without a power indicator, that field is never written.
  Slot Status is written only with bits the service has just read set.
  Interrupt enables are never set: the service polls.

The kernel side (`kernel_pci_config::hotplug`) is built only with the
`pcie-hotplug-smoke` feature:

- Scope: function 0 of every bridge on segment 0, at a bus covered by a
  committed `_OSC` grant (ADR-0301).
- Writes: legacy configuration mechanism #1, 16-bit writes
  (`pci::legacy_write_u16`).
- Timing: it polls every 10 ms against PIT channel 0 for up to 40
  seconds, with interrupts disabled. It refuses to run if they are
  enabled.

`scripts/pcie_hotplug_smoke.py` drives QEMU through QMP:

1. `device_add` an EDU into the empty slot.
2. Expect `InsertRequested` then `Added id=0x11e81234` at least 5000 ms
   later.
3. `device_del` it.
4. Expect `RemoveRequested` then `Removed` at least 5000 ms later, and
   QEMU's `DEVICE_DELETED` for that device. The kernel keeps servicing
   its slots for one more second, and in that time QMP `query-pci` must
   no longer list the device.
5. Expect no event on the other slot and no fault event.

## Consequences

- WolfOS now services the slots it took from firmware, but only in a
  proof flavor. A production caller needs the following first:
  - a time source shared with the scheduler;
  - a hot-plug interrupt or a scheduled poll;
  - a driver-ownership check in `quiet`, so a bound driver is stopped
    through its lifecycle (ADR-0146) before power-off.
- No device added this way is enumerated, given BARs, bound or allowed
  DMA. Production DMA stays denied.
- Writes reach the slot registers through legacy mechanism #1. A slot on
  another segment, or a capability above 0xfc, is not serviced.
- The service does not save and restore the port's PCI Express
  capability across power transitions. The PCI Firmware Specification
  expects that when native hot-plug is taken, so that duty stays open.
- Evidence:
  - Host tests: `pcie_hotplug` (14), `slot_functions_quiet`,
    `slot_capability`, and the smoke validator (7).
  - QEMU: the `pcie-hotplug-smoke` CI step.
  - Physical hardware: none. Real controllers can differ (for example,
    Command Completed errata that pciehp works around); nothing here is
    claimed for them.
