# ADR-0186: The interrupts-masked step is read back from the device

Status: Accepted (draft PR; host tests only; no QEMU or physical hardware)

## Context

The first init step of a native driver is "interrupts masked" (ADR-0146).
It is also the last teardown step. Until now both were caller reports,
like the bus-master step before ADR-0185. A caller could claim a device
was masked while INTx, MSI or MSI-X could still signal. That device could
then interrupt before its handler was installed, or after a stopped
instance released its vector.

## Decision

- `record_init` and `record_teardown` refuse `InterruptsMasked` with
  `InterruptMaskNeedsReadback`.
- `confirm_interrupts_masked(config)` records the step:
  - while Loading, only as the first init step;
  - while Stopping, only when it is the next, and so the last, teardown
    step.

  Out of order, the journal refuses before any read. The supervisor
  reads the admitted function through the read-only `PciConfigRead`.
  The caller supplies only the reader.
- `interrupt_mask_state` (group audit) refuses an absent function or an
  out-of-range address. It reads the status/command dword and requires
  INTx Disable (`PCI_COMMAND_INTX_DISABLE` 0x400). If status advertises a
  capability list (`PCI_STATUS_CAP_LIST` 0x10), it walks the list from
  0x34:
  - pointers must be at least 0x40 and dword-aligned;
  - there are at most 48 hops (the most that fit below 0x100);
  - an all-ones header refuses;
  - an MSI capability (0x05) with Enable (bit 0 of Message Control) set
    is a source;
  - an MSI-X capability (0x11) with Enable (0x8000) set and Function Mask
    (0x4000) clear is a source.

  It then reads the command word again, and the word must not have
  changed. The result is Masked, Unmasked or Unreadable. Only Masked
  records the step.
- These encodings are taken from both `refs/linux-v6.12/pci_regs.h` and
  QEMU 8.2.2. For QEMU this ADR adds `refs/qemu-v8.2.2/msix.c` and
  `refs/qemu-v8.2.2/standard-headers-pci_regs.h`, with their SHA-256 sums
  in the folder's `SHA256SUMS` and their sources in `SOURCES.amd`. QEMU's
  `msix.c` treats "enabled and not mask-all" as the only state that
  delivers.
- Per-vector MSI and MSI-X masks are not read. A disabled or
  function-masked capability cannot signal whatever they say. An enabled
  and unmasked capability counts as a source even if every vector is
  masked. That is a refusal, never a false "masked".

## Consequences

- No driver instance can reach its handler-install step, or finish a
  stop, while its own function reads back able to interrupt.
- Teardown's last step now means "left unable to interrupt", not
  "unmasked again". Masking still comes after the handler teardown step
  in the journal's reverse order, so a driver must keep its handler until
  the device is masked. Moving the mask earlier in teardown would change
  the journal order. That is a separate decision.
- Production is unchanged: no instance loads, and nothing here writes a
  device register.

## Evidence

- Host: 335 driver-security tests pass (4 new):
  - INTx, MSI and MSI-X states, a second capability through the chain,
    no walk without the status bit, malformed and looping lists, a
    48-entry chain, an unstable command word, and absent or out-of-range
    functions;
  - init and teardown order, bare reports refused, and the exact
    function read.
- 26 mutations were run and 24 caught. The two survivors are equivalent
  and cannot be told apart from outside:
  - a 49-hop limit, because only 48 distinct aligned pointers exist, so
    any longer walk is a loop that still refuses;
  - dropping the all-ones header check, because its next pointer 0xff is
    unaligned and refuses anyway.
- `make test` rc 0. Default and `qemu-iommu-smoke` kernel builds are at
  their warning baselines (353, 287).
- No QEMU and no physical hardware evidence. No driver uses this path yet.
