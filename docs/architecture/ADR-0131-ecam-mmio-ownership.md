# ADR-0131: ECAM must not alias interrupt or IOMMU registers

## Status

Accepted. Before any configuration read through an MCFG region, the
kernel checks that no region overlaps the local APIC, an I/O APIC or a
declared IOMMU unit's registers. On an overlap, or when any of those
owners is not known in full, no ECAM read happens. Nothing new is
mapped or written. Production DMA stays denied.

## Context

ADR-0127 validated MCFG alone: alignment, bus range, span arithmetic
and overlap between its own entries. ADR-0128 then mapped one 4 KiB
function page through the read-only window. A firmware table that
placed an ECAM region over interrupt or IOMMU registers would still
pass both, and a read there would touch those devices instead of PCI
configuration space. Reads from such registers are not guaranteed to
be side-effect free, and the values would be trusted by the ACS and
group audits (ADR-0129, ADR-0130).

## Decision

- `MadtSummary` keeps every I/O APIC register address (up to
  `MAX_RECORDED_IO_APICS` = 16). `io_apic_bases()` returns `None` when
  the table listed more, so a check is never made on a partial list.
- `OwnedWindows` collects page-rounded windows: the local APIC page,
  each I/O APIC page, and each declared DMAR or IVRS unit with an
  assumed 64 KiB register set. 64 KiB is larger than either VT-d's
  first page or AMD-Vi's register set, so an overlap is over-reported,
  never missed. Any unlisted owner (too many I/O APICs, a DMAR or IVRS
  unit list that overflowed, or a full window array) makes the set
  incomplete.
- `ecam_mmio_conflict` compares each region's full bus span against
  every window.
- `acpi_walk` prints exactly one ownership line after
  `WOLFOS_ACPI_MCFG_OK`:
  - `WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows=N iommu_units=M`,
    then the ECAM probe and the port report run as before;
  - `status=conflict segment= base= window=base+length ecam=0`, or
    `status=unknown reason=no_madt|unrecorded_owner ecam=0`, and no
    ECAM read happens. Like a bad MCFG, this never stops the boot.
- The VT-d smoke validator requires `status=clear windows=3
  iommu_units=1` before the probe; the PCIe ACS smoke requires
  `windows=2 iommu_units=0`. q35 has one local APIC and one I/O APIC.

## Not covered

HPET, TPM and other firmware-described MMIO are not in the set yet:
WolfOS does not parse their tables. The check is against what WolfOS
itself owns or will drive, not a complete physical map. Validated on
QEMU q35 only; no physical machine has run it.
