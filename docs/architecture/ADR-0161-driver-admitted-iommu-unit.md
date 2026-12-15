# ADR-0161: The driver admission names the IOMMU unit its DMA proof covered

Status: Proposed (draft PR, stacked on ADR-0160)

## Context

ADR-0160 bound a driver's DMA attachment to the domain id its admission
proved isolated. Domain ids are per IOMMU unit, and a segment can have
several units, so the same id behind another unit was still accepted.
The group audit already checks that the firmware group's translating unit
(`FirmwareIsolationGroup::register_base`) is one the OS enabled, but the
result (`AuditedGroup`, `GroupIsolationProof`) dropped the unit.

## Decision

1. `AuditedGroup` keeps the audited group's unit base, and
   `GroupIsolationProof` carries it. A proof with unit base 0 is refused.
2. `DmaProofBundle::unit_base` exposes it and `admit_selected_driver`
   copies it into `DriverAdmission::dma_unit`.
3. The supervisor keeps the admitted unit per epoch and
   `record_dma_attached` refuses a target whose unit base differs, with
   the same `DmaDomainNotAdmitted` error as a wrong id.

## Sources for the encodings

No hardware encoding. The unit base is the DRHD / IVHD register base the
ACPI resolvers already parse (ADR-0120).

## Evidence

- Host tests: 253 pass. The group audit test checks the audit names the
  unit. The end-to-end admission test refuses domain 3 behind another
  unit and domain 4 behind the right one, then records domain 3 behind
  the proved unit. The lifecycle test shows a restart admitted behind
  another unit refuses the earlier epoch's unit. A zero-unit group proof
  is refused.
- Mutations caught: dropping the unit check, not updating the unit on
  restart, minting the admission or the audit with a fixed unit, and
  dropping the zero-unit refusal. One equivalent survivor: replacing
  `unit_base()` with the test fixture's own constant.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test` passes.
- Host-test evidence only.

## Limits

- The IOMMU family is not compared separately; unit bases are distinct
  MMIO addresses, so a unit base names one family.
- No admission is minted in the kernel; production DMA stays denied.
