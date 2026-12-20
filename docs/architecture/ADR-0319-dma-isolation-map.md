# ADR-0319: Per-function DMA isolation map at boot

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

Boot detection (ADR-0110 onward) confirms each remapping unit the
firmware declares and prints one platform-wide line:
`WOLFOS_DMA_EVIDENCE detection_ready=… permits_dma=0`. That line
answers "is there an IOMMU". A driver binding asks a narrower
question, per function:

- Does any unit translate this function at all?
- Does the firmware name it unambiguously, or only through a
  catch-all (DMAR include-all, IVHD all-requesters)?
- Does the claim enumerate the function's whole isolation group?
- Is that unit translating now?

The pieces to answer it existed, but had no production caller and
sat behind `dead_code` allowances:

- `vtd_isolation` derives the binding gate's six evidence properties
  from a unit's registers and tables. It was reached only by the
  NVMe and VT-d interrupt-remapping proofs.
- `acpi_tables` resolves a function to its claiming unit
  (`dmar_translated_endpoint`, `ivrs_translated_endpoint`) and
  enumerates the unit's group (`dmar_isolation_group`,
  `ivrs_isolation_group`). Those were reached only by the QEMU
  IOMMU smokes and host tests.

## Decision

1. **Detection keeps what it read.** `IommuDetection` records, for
   each verified unit, its segment, register base and live state:
   - VT-d: GSTS and RTADDR (offset 0x20, Linux 6.12
     `intel-iommu.h` `DMAR_RTADDR_REG`), plus the table address width.
   - AMD-Vi: CONTROL IommuEn as read back.
   The VT-d read adds one 64-bit read inside the page detection
   already maps read-only, uncached and non-executable. No register
   is written.

2. **One map, built after detection.** `acpi_walk` reloads the
   selected backend's table (DMAR or IVRS) with the discovery walk's
   validation, then visits every PCI function on segment 0:
   - Claim: the translating unit by the same narrow resolution a DMA
     domain is bound through, and that unit's firmware group for
     completeness. A resolution error is `refused`; no unit is
     `unclaimed`.
   - Live: the claiming unit's recorded state, or `Unverified`.
   - `driver_security::isolation_map::classify` turns the pair into
     the function's evidence. For VT-d it is `vtd_isolation::evidence`
     with no table read: at boot no translation table is the
     kernel's, so `root_table` and `context_table` are zero.

3. **Fails closed.** A claim and a live state of different
   families, or a claim on a unit detection did not verify, gives no
   property. A unit firmware left translating gives
   `iommu_unit_enabled` and, with VT-d remapping latched and
   compatibility format off, `interrupt_remapping_enabled`. It never
   gives table, group, domain or mapping properties, because the
   tables it walks are not the kernel's. AMD-Vi has no verified
   remapping producer, so it never reports remapping.

4. **Serial evidence.**
   - Up to 24 lines: `WOLFOS_DMA_ISOLATION bdf=… claim=… unit=…
     group_complete=… members=… unit_verified=… translating=… ir=…
     evidence=<six digits> first_missing=… permits=0`.
   - One summary: `WOLFOS_DMA_ISOLATION_MAP backend=… functions=…
     named=… catch_all=… unclaimed=… refused=… group_complete=…
     unit_unverified=… translating=… ir=… attached=… permits=… dma=0`.
   - `WOLFOS_DMA_ISOLATION_ERROR permits_dma_at_boot` if any function's
     evidence ever permits DMA at boot. That would be a broken
     invariant.

5. **Warnings closed by use, not by allowance.**
   - `vtd_isolation` loses its module-wide `dead_code` allowance.
   - `DmaIsolationEvidence::flags` and `first_missing` lose their
     test-only allowances.
   - 17 `dead_code` allowances in `acpi_tables` are removed. Four
     test-build allowances remain: accessors the host tests bypass
     by reading fields directly.
   - Test-only driver APIs are narrowed to `#[cfg(test)]`:
     - the superseded `RollbackLedger` family;
     - the production-registry wrappers `verify_manifest_signature`
       and `verify_driver_package`;
     - the `DeviceBinding` accessors;
     - the release token's `driver_id` and `release_sequence`.
     Production verifies through the admission pipeline's registry
     form.

## Evidence

- Host: `isolation_map` tests cover:
  - an idle unit;
  - a translating unit;
  - compatibility-format interrupts;
  - a partial enable;
  - unverified and foreign units;
  - AMD-Vi;
  - the tally and claim names.
- QEMU (`qemu-iommu-smoke`, QEMU 8.2.2 intel-iommu): QEMU's DMAR
  names every device on bus 0 by endpoint scope and adds an I/O APIC
  scope (`acpi-build.c` `build_dmar_q35`), so the check is:
  - every function is claimed `endpoint` by the detected unit;
  - no group is complete;
  - nothing translates, is attached or is permitted;
  - the EDU function the proof later programs is in the map;
  - the map sits between detection and the proof's first register
    read.
- QEMU (`qemu-amdvi-smoke`): every function is mapped to the
  detected unit or left unclaimed, none refused. Nothing translates,
  remaps, attaches or is permitted.
- Physical hardware: none.

## Consequences

- A function behind no unit, or behind a catch-all claim, is now
  visible at boot. So is a unit that firmware left translating.
- Production DMA stays denied. The map reads no table it does not
  own and mints no proof.
- Segments other than 0 are not mapped: the walk uses legacy
  configuration access, like boot admission.
