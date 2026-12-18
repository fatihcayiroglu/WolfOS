# ADR-0185: Bus mastering is recorded from the device's own command register

Status: Accepted (draft PR; host tests only; no QEMU or physical hardware)

## Context

ADR-0146's driver supervisor journals each init step and plays teardown
back in strict reverse order, so bus mastering goes off before the DMA
domain is released (ADR-0158). The DMA step already needs evidence: the
attached domain on init, the allocator's release receipt on teardown.
The bus-master step did not. `record_init(BusMasterEnabled)` and
`record_teardown(BusMasterEnabled)` were a caller's word. A caller that
claimed bus mastering was off, while the device could still master,
would let the DMA domain be torn down under a live bus master. That is
the gap the reverse-order rule exists to close.

## Decision

- `record_init` and `record_teardown` refuse `BusMasterEnabled` with
  `BusMasterNeedsReadback`.
- `confirm_bus_master_enabled(config)` (Loading) and
  `confirm_bus_master_disabled(config)` (Stopping) read the instance's own
  PCI function through the read-only `PciConfigRead` (ADR-0120/0132),
  which has no write method. The supervisor builds the address from the
  instance's admitted location. The caller supplies only the reader.
- `bus_master_state` (group audit) reads the ID dword and refuses an
  absent function (vendor 0xffff) or an out-of-range device or function.
  It then reads the command word twice and refuses two reads that
  disagree or an all-ones word. Otherwise it returns bit 2, Bus Master
  Enable. That is `PCI_COMMAND` 0x04 / `PCI_COMMAND_MASTER` 0x4 in
  `refs/linux-v6.12/pci_regs.h`, the same constant QEMU 8.2.2 tests in
  `refs/qemu-v8.2.2/pci.c`. It is the bit the group audit already checks
  for other group members.
- Init records the step only when the bit reads set: `BusMasterNotEnabled`
  when clear, `BusMasterUnreadable` otherwise. Teardown completes the
  step only when the bit reads clear: `BusMasterStillEnabled` when set.
  A refusal leaves the step open, so the DMA receipt and `finish_stop`
  stay refused. Teardown checks the journal order before it reads.
- In the kernel, `KernelPciConfig` reaches segment 0 through legacy
  mechanism #1. Any other segment reads all ones, so the step refuses
  there rather than trusting a report.

## Consequences

- The DMA domain of a driver instance can no longer be released while
  the device's own register says it can still master.
- Production is unchanged: no instance loads (no keys, no native binding,
  production DMA denied), and nothing here writes a device register.

## Evidence

- Host: 331 driver-security tests pass. There are 4 new tests: bare
  reports refused; init readback of a clear bit, an absent or foreign
  function, a sibling with the bit set, unstable reads, an all-ones word
  and an absent ID; teardown with the bit still set, then cleared, and a
  refusal before any read when out of order; the exact segment, bus,
  device and function read; `bus_master_state` bit and range checks. 18
  mutations of the new code were all caught.
- `make test` rc 0. Default and `qemu-iommu-smoke` kernel builds are at
  their warning baselines (353, 287).
- No QEMU and no physical hardware evidence. No driver uses this path yet.
