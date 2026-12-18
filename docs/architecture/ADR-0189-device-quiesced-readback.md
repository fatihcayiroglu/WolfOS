# ADR-0189: The device-quiesced step is read back from the device

Status: Proposed (draft PR, stacked on ADR-0188; host tests only; no
QEMU or physical hardware)

## Context

A native driver's second init step is "device quiesced" (ADR-0146). The
same step is undone during teardown, after Bus Master Enable is
confirmed clear (ADR-0185) and before the final interrupt mask
(ADR-0186). Until now it was the caller's bare report. A caller could
claim a device was quiet while it could still master the bus,
interrupt, or have requests in flight. The supervisor would then go on
to configure registers or, during teardown, finish stopping a function
that was still busy.

What "quiet" means inside a device's own engines is device-specific and
cannot be read generically. Three parts of it can be read from any
function's configuration space, and both QEMU v8.2.2 and Linux v6.12
define them the same way (`wolfos/refs`, SHA-256 sums recorded there):

- Bus Master Enable, `PCI_COMMAND_MASTER` (command bit 2).
- The interrupt sources of ADR-0186: INTx Disable, MSI Enable, and
  MSI-X Enable / Function Mask.
- On PCI Express, Device Status' Transactions Pending:
  - `PCI_EXP_DEVSTA` is at 0x0a in the PCI Express capability
    (`PCI_CAP_ID_EXP` 0x10).
  - `PCI_EXP_DEVSTA_TRPND` is 0x0020.
  - Linux 6.12's `pci_wait_for_pending_transaction` (`drivers/pci/pci.c`)
    polls exactly this bit before a function-level reset. It treats a
    conventional function as having nothing pending.

## Decision

- `pcie_acs::pending_transactions(cfg)`:
  - finds the PCI Express capability through the same walk as the
    Phantom Functions check (ADR-0133);
  - reads the dword at capability + 0x08 (Device Control low, Device
    Status high) and tests bit 21;
  - gives `Conventional` when there is no capability list or no PCI
    Express capability;
  - refuses, rather than calling the function conventional, when the
    function is absent, the list is malformed, the dword reads all ones,
    or Device Status would lie at or above 0x100.

  It never writes. Device Status' write-one-to-clear bits stay as they
  are.
- `group_audit::quiesce_state` gives `Quiesced` only when all of these
  hold:
  1. Bus Master Enable reads clear (two equal reads, ADR-0185);
  2. Transactions Pending is clear, or the function is conventional;
  3. every interrupt source is masked (ADR-0186);
  4. Bus Master Enable still reads clear afterwards.

  Otherwise it names the first failure: `BusMasterEnabled`,
  `TransactionsPending`, `InterruptsUnmasked` or `Unreadable`. A change
  of Bus Master Enable during the read gives `Unreadable`, so a clear
  Transactions Pending is never taken from a function that started
  mastering again.
- `record_init` and `record_teardown` refuse `DeviceQuiesced` with
  `QuiesceNeedsReadback`.
- `confirm_device_quiesced(config)` records the step:
  - while Loading, only when it is the next init step (after the
    confirmed mask);
  - while Stopping, only when it is the next teardown step.

  Out of order, the journal refuses before any read. On a refusal
  (`QuiesceBusMasterEnabled`, `QuiesceInterruptsUnmasked`,
  `TransactionsPending`, `QuiesceUnreadable`) the step stays open. The
  caller may read again later; the supervisor itself never waits or
  writes.
- Test-only: `FakeFunction.command_change_at` moves the read from which
  `command_after_first` is served (default 1, the old behaviour), so a
  test can flip Bus Master Enable at each of the seven command reads.

## Consequences

- Of the generic init and teardown steps, only "registers configured"
  is still a caller report. Its content is the driver's own register
  programming, which has no generic readback. It will need a per-driver
  ABI.
- "Quiesced" now means the configuration-space part of quiet. A device
  whose engine is still running with Bus Master Enable clear, interrupts
  masked and nothing pending cannot write memory or signal. Its internal
  state is still the driver's to reach.
- A conventional PCI function has no pending-transaction bit, so for it
  only Bus Master Enable and the interrupt sources speak.
- Production DMA stays denied. No driver can be admitted in production
  (ADR-0159). This is host-test evidence only. No QEMU or physical
  device was used for this ADR.
