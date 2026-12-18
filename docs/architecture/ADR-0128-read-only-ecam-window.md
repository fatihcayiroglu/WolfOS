# ADR-0128: Read-only ECAM window

## Status

Accepted for one read-only probe at boot. The kernel can now open a
single function's 4 KiB enhanced configuration page and read it
through `pcie_acs::ExtConfigRead`. It reads only 00:00.0 today, to
check that ECAM and legacy mechanism #1 agree. The ACS path policy
(ADR-0126) is not yet wired to discovered bridges, the group audit
still refuses every device behind a bridge, and production DMA stays
denied.

## Context

ADR-0127 gives the ECAM regions from MCFG without mapping anything.
ADR-0126 needs reads past offset 0x100. The mapping pattern is the
one IOMMU detection already uses (`iommu_detect::read_unit`): a
dedicated slot, a firmware-declared aperture outside RAM, no
cacheable HHDM alias, PAT entry 3 strong UC, map, check the
translation, read, unmap, check the slot is empty.

## Decision

- `ecam_window::with_function(hhdm, memmap, mcfg, segment, bus,
  device, function, read)` maps the function's page at
  `0x0000_4000_0020_0000` as PRESENT | NO_CACHE | WRITE_THROUGH |
  NO_EXECUTE, with no WRITABLE and no USER bit, runs `read`, and
  unmaps it before returning.
- It refuses, leaving the page tables as they were, when interrupts
  are enabled, PAT entry 3 is not UC, no MCFG region covers the
  segment and bus, the page overlaps RAM, firmware or framebuffer
  memory, an HHDM alias of the page is mapped, the slot is occupied,
  or the mapping does not translate to the expected frame.
- A failed unmap returns `EcamError::Rollback`, and the boot stops
  (`WOLFOS_ECAM_PROBE_ERROR mapping_rollback`).
- `MappedFunction` can only be built inside `with_function` and is
  only lent to the closure, so a read cannot outlive the mapping.
  Offsets past 4 KiB or not dword aligned read as all ones, which
  every ADR-0126 check already treats as a refusal. There is no
  write method.
- The ACPI walk reads 00:00.0's identity (offset 0) and class and
  revision (offset 8) through the window and through 0xCF8/0xCFC,
  and reports `WOLFOS_ECAM_PROBE ... match=1|0 ext_header=...
  readonly=1 unmapped=1`, or `status=refused reason=...`. Only the
  rollback case is fatal.
- The VT-d smoke validator (q35) requires exactly one probe line,
  `match=1`, and checks the four values itself rather than trusting
  the kernel's flag: equal identities, equal class/revision, and a
  vendor that is not all ones.

## What this does not prove

An agreeing read on QEMU's emulated host bridge is emulator evidence
for the mapping path only. It says nothing about ACS on real
hardware, and nothing about devices behind bridges. No physical
machine has run this probe.

## Next

Walk bridges from their secondary/subordinate bus numbers, read each
port's PCI Express and ACS capabilities through the window, and feed
`pcie_acs::audit_path` into the group audit for switch members only.
A CI machine with a `pcie-root-port` would give the first real ACS
reads; QEMU's root port ACS source must be checked before relying on
what it reports, and nothing here writes ACS control.
