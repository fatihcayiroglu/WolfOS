# ADR-0192: The registers step is read back through the function's own memory BAR

Status: Accepted (draft PR; host tests and a QEMU EDU smoke; no physical hardware)

## Context

ADR-0146's driver supervisor journals each init step. ADR-0185 and
ADR-0189 made the bus-master and quiesce steps read the function's own
configuration space instead of trusting the caller. `RegistersConfigured`
was the last init step still recorded on a caller's word:
`record_init(RegistersConfigured)` and `record_teardown(RegistersConfigured)`
journaled whatever the driver said. A driver that never programmed its
device, or never reset it on the way out, could still report the step done.

## Decision

- `record_init` and `record_teardown` refuse `RegistersConfigured` with
  `RegistersNeedReadback`.
- `confirm_registers(ledger, window, config, mmio, checks)` records the step
  in Loading or in Stopping, only in its turn. Out of order is
  `Journal(InvalidInitialization)` and Running is `WrongPhase`, both before
  any read.
- The window must be a live `Memory` lease in this ledger owned by the
  instance's own function (`ResourceLedger::memory_of` checks ledger id,
  owner and generation). Anything else is `RegisterWindowInvalid`, with no
  read.
- `register_readback::verify_registers` then does the following, with no
  config or MMIO write anywhere:
  1. Validates every check before reading anything: at most 8, 4-byte
     aligned, non-zero mask, `expected` inside `mask`, and `offset + 4`
     inside both the lease and the BAR's alignment bound (below).
  2. Decodes the function's own BARs from configuration space
     (`memory_bar_bases`). It refuses an out-of-range location, an absent
     function (all ones, or vendor 0xffff) and any header type other than 0
     after the multi-function bit is masked off. I/O BARs and reserved
     memory types are skipped. A 64-bit BAR joins the next slot only when
     one exists. The ID dword is read again at the end, and a change refuses.
  3. Refuses an unreadable command word, and Memory Space Enable clear
     (`MemoryDecodeOff`).
  4. Requires the window base to equal one of the decoded BAR bases
     (`WindowNotOwnBar`).
  5. Reads each register twice. Unreadable, a change under the mask
     (`Unstable`) or a masked value other than `expected` (`Mismatch`)
     refuses and leaves the step open.
- Teardown uses the same call with the driver's reset values.

### The alignment bound instead of BAR sizing

Sizing a BAR means writing all ones to it, which is a register write this
step must not make. QEMU 8.2.2 `hw/pci/pci.c` asserts `is_power_of_2(size)`
and sets the BAR's writable mask to `~(size - 1)` (lines 1310 and 1326), so
a programmed base is aligned to its size. The BAR therefore spans at most
`base & -base` bytes. The readback bounds every offset by the smaller of the
lease length and that bound. It may be smaller than the real BAR, never
larger.

### Encodings

Each one is taken from places where Linux 6.12 `include/uapi/linux/pci_regs.h`
and QEMU 8.2.2 `include/standard-headers/linux/pci_regs.h` agree (copies and
SHA256SUMS under `refs/`):
`PCI_COMMAND` 0x04, `PCI_COMMAND_MEMORY` 0x2, `PCI_HEADER_TYPE` 0x0e with
mask 0x7f and `PCI_HEADER_TYPE_NORMAL` 0, `PCI_BASE_ADDRESS_0` 0x10,
`PCI_BASE_ADDRESS_SPACE_IO` 0x01, `PCI_BASE_ADDRESS_MEM_TYPE_MASK` 0x06,
`_TYPE_32` 0x00, `_TYPE_64` 0x04, `PCI_BASE_ADDRESS_MEM_MASK` `~0x0f`.

## What this proves, and what it does not

It proves that the registers the driver named hold the values the driver
named, read twice without change, through a window that is this function's
own decoding memory BAR. It does not prove that those values are right for
the device. The expectations are the driver's. This step closes "the driver
said so without the device agreeing", not "the driver is correct".

## Evidence

- Host tests only: `driver-security-tests` 365 passed (358 before), 5
  warnings that predate this change. Kernel warning counts unchanged
  (default 353, `qemu-amdvi-smoke` 289, `qemu-iommu-smoke` 287).
  `make test` rc 0.
- Mutation runs on `register_readback.rs` and `confirm_registers`: every
  mutant caught except two that are equivalent. `window_base == 0` is
  already refused by the alignment bound (base 0 bounds every window to
  nothing). `ledger.owns(window)` is already implied by `memory_of`, which
  checks the same ledger id and generation. Both are kept as defence in
  depth.
- QEMU (`make qemu-iommu-smoke`, emulator only): `verify_registers` runs
  against QEMU's EDU device while its BAR0 page is mapped uncached. It reads
  config space through legacy mechanism #1 and the identification register
  at BAR0 offset 0 (0x010000ed in QEMU 8.2.2 `hw/misc/edu.c`, case 0x00).
  The stage turns Memory Space Enable off and on, on EDU only and with bus
  mastering off, and then restores the command word the firmware left. The
  checker requires one `WOLFOS_REGISTER_READBACK` line before the VT-d
  register snapshot, with all of these: decode off refused with no MMIO
  read, a match, a mismatch reporting 0x010000ed, a window other than the
  BAR refused, an offset past the window refused, exactly 4 MMIO reads, and
  the command word restored. Reads go through the kernel's read-only BAR
  window (ADR-0193).
- No physical hardware. There is no production caller: no driver loads
  while the trusted key lists are empty and DMA isolation evidence denies all.
