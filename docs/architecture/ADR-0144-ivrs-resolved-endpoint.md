# ADR-0144: AMD-Vi endpoints resolved from IVRS

Status: Proposed (draft PR, stacked on ADR-0143)

## Context

ADR-0143 made a `TranslatedEndpoint` the only way to name the unit that
translates a PCI function, but only DMAR (VT-d) could mint one. The
AMD-Vi QEMU smoke still chose its unit with `IvrsHardwareBlock::
contains_device` per block and its own ambiguity check, separate from
`ivrs_isolation_group`, which already merges split IVHD blocks, refuses
contradictory claims and treats unenumerated alias-style entries in the
same segment as ambiguity for all-device and unclaimed outcomes.

## Decision

- `ivrs_translated_endpoint(blocks, segment, bus, device, function)`
  builds the requester ID, resolves it with `ivrs_isolation_group`, and
  mints a `TranslatedEndpoint` with claim `IvrsSpecific` or `IvrsAll`.
  An unclaimed requester is `UnclaimedDevice`; a bad BDF or a zero or
  unaligned register base is `InvalidIvrs`.
- The AMD-Vi smoke resolves the EDU requester once, accepts only a
  specific claim, and then selects the IVHD block whose segment and
  register base match the resolved unit (the block's own IOMMU device ID
  is still read from it). It prints
  `WOLFOS_QEMU_AMDVI_ENDPOINT_RESOLVED device=… unit=0xfed80000
  claim=specific source=ivrs`, and the script requires it exactly once,
  before the first register read of the proof.
- QEMU 8.2.2 `build_amd_iommu` emits a type-0x02 select entry for each
  root-bus device and, with interrupt remapping, a type-0x48 special
  entry (refs/qemu-v8.2.2/acpi-build.c). The special entry only marks
  the group incomplete; a select entry is a specific claim.

## Evidence

- Host tests: 207 pass. A new test covers specific, all, unclaimed,
  other segment, bad BDF, ambiguous and bad-base cases.
- Mutations that each fail a test: dropping the base alignment check,
  building the requester ID with the wrong device shift, reporting an
  all-device claim as specific, and dropping the script's ordering check.
- `make test` passes. Kernel warnings unchanged (363 default, 294 VT-d
  smoke, 296 AMD-Vi smoke).
- The real QEMU run of this head is the CI run on the PR.

## Limits

- The AMD-Vi smoke programs its device table directly; it does not yet
  build a `DmaDomain`, so the endpoint does not reach a domain there.
- `IvrsHardwareBlock` keeps public header fields; firmware tables are
  claims, not isolation proof.
- QEMU only; no physical-hardware claim. Production DMA stays denied.
