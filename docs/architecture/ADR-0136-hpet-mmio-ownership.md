# ADR-0136: HPET register blocks in the ECAM ownership check

## Status

Accepted as boot diagnostics, extending ADR-0131. The kernel still
makes only read-only ECAM reads, and production DMA stays denied. TPM
MMIO is still not covered.

## Context

ADR-0131 refuses every ECAM read when an MCFG region overlaps the
local APIC, an I/O APIC or a declared IOMMU unit. It recorded HPET and
TPM as missing owners. The kernel's HPET clock maps the block at the
fixed address `hpet_clock::HPET_MMIO_BASE` (0xfed00000). It does this
whether or not firmware declares that block, and firmware may also
declare other HPET blocks.

## Decision

- `acpi_tables::parse_hpet` reads the HPET table (layout from Linux
  v6.12 `actbl1.h`, `struct acpi_table_hpet`, packed). It needs 56
  bytes, a system-memory Generic Address Structure (space 0, from
  `actypes.h`), a non-zero base, and a 1 KiB block that does not wrap.
  These headers are saved under `refs/linux-v6.12/` with their SHA-256
  sums.
- `HpetBlocks` keeps up to eight blocks. A malformed or surplus HPET
  table leaves the set unknown, which refuses ECAM
  (`status=unknown reason=unrecorded_owner`).
- `OwnedWindows::add_hpet` owns the pages that hold each block. The
  ownership check adds every firmware block, plus the kernel clock's
  fixed block when firmware did not name it.
- The ownership line gains `hpet_blocks=N`. QEMU 8.2.2 q35 declares
  exactly one block, at 0xfed00000 (`hw/i386/acpi-build.c`
  `build_hpet`, `include/hw/timer/hpet.h` `HPET_BASE`, both saved under
  `refs/qemu-v8.2.2/`). Both validators therefore require
  `hpet_blocks=1` and `windows = 3 + iommu_units`.

## Consequences

- An MCFG region that aliases an HPET block now refuses every ECAM
  read.
- Host tests: QEMU-shaped HPET parse and its refusals, block capacity
  and malformed tables, page-straddling ownership and an aliasing
  MCFG. Mutation: 6 of 6 killed.
- TPM is still open. A FIFO TPM's localities are known from the TPM2
  table. A CRB TPM's command and response buffers are named only in
  its control area, which would have to be read first. Until that is
  done, TPM registers are not in the owned set.
