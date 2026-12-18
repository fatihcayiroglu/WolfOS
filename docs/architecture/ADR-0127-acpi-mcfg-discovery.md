# ADR-0127: ACPI MCFG discovery for enhanced configuration access

## Status

Accepted for discovery only. The boot ACPI walk now parses MCFG and
reports each enhanced configuration (ECAM) region, but nothing maps
or reads through it. The ACS path policy (ADR-0126) still has no
reader, the group audit still refuses every device behind a bridge,
and production DMA stays denied.

## Context

ADR-0126 needs each port's 4 KiB configuration space. The legacy
0xCF8/0xCFC mechanism reaches only the first 256 bytes; ACS lives in
the extended space. On x86 the extended space is memory-mapped, and
firmware describes where in the ACPI MCFG table.

Sources, saved with SHA-256 sums under `refs/qemu-v8.2.2/`:
`acpi_pci.c` (`build_mcfg`, citing PCI Firmware Specification 3.0,
4.1.2: 8 reserved bytes after the ACPI header, then 16-byte entries
of base, segment, start bus, end bus and 4 reserved bytes) and
`pcie_host.h` (`PCIE_MMCFG_*`: bus number at bit 20, device/function
at bit 12, a 12-bit offset).

## Decision

- `acpi_tables::parse_mcfg` keeps up to eight regions and refuses:
  non-zero reserved bytes, no entries, a partial entry, more than
  eight entries, a base not 1 MiB aligned, a start bus other than 0,
  a base whose 256-bus span would reach 2^52, and two entries that
  share a segment/bus range or overlap in physical address.
- The start-bus rule is the conservative part: QEMU always writes 0,
  and where firmware places the base for a non-zero start bus is not
  checked against a source here, so such a table is refused rather
  than guessed.
- `EcamRegion::config_address` computes a function's dword address
  (device 0-31, function 0-7, aligned offset below 4 KiB) and returns
  `None` outside the region.
- The ACPI walk reports `WOLFOS_ACPI_MCFG_REGION` per region and
  `WOLFOS_ACPI_MCFG_OK regions=N host_bridge_window=... mapped=0
  ecam=0`, or `status=absent|invalid|duplicate`. A bad MCFG never
  fails boot: it only means no extended configuration access.
- The VT-d smoke validator (q35) requires one MCFG summary that
  matches its region lines, a segment-0 region from bus 0, and a
  host bridge window equal to that region's base.

## Next

A read-only ECAM window: map one function's 4 KiB uncached and
non-executable, only inside an MCFG region and outside RAM, read it
through `pcie_acs::ExtConfigRead`, and unmap. Then the topology walk
that builds each endpoint's port path from bridge bus numbers, and
wiring `audit_path` into the group audit for switch members only.

## Evidence

Host: two parser tests (176 total pass, 5 warnings unchanged); 20 of
20 mutants killed. Kernel warnings unchanged (366/298/296). Python
smoke tests 17/17. QEMU: the q35 run of this branch is the first
time the parser sees real firmware's table.
