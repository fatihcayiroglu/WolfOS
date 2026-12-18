# ADR-0160: A driver attaches only the DMA domain id its admission proved isolated

Status: Proposed (draft PR, stacked on ADR-0159)

## Context

`admit_selected_driver` (ADR-0159) accepts a `DmaProofBundle` only when
its domain is backed by a live `DmaDomain` ledger lease owned by the bound
function. The supervisor's `record_dma_attached` (ADR-0158) then accepted
any domain for the same PCI function. A driver admitted on the proof for
domain 3 could record an attachment to domain 4, which no proof covered.

## Decision

1. `DriverAdmission` records the proof bundle's domain id
   (`dma_domain`). Only `admit_selected_driver` sets it, from the bundle
   the gates accepted.
2. `DriverInstance` keeps the admitted id for the current epoch and
   replaces it on each restart from the fresh admission.
3. `record_dma_attached` refuses a target whose domain id is not the
   admitted one with `DmaDomainNotAdmitted`, after the same-function
   check. The step stays open.

## Sources for the encodings

No hardware encoding. Software state on top of ADR-0158 and ADR-0159.

## Evidence

- Host tests: 253 pass. The end-to-end authorization test now attaches
  through an admission minted from a signed test package and a proof
  bundle for domain 3: domain 4 is refused, domain 3 is recorded. A new
  lifecycle test shows a restart admitted for domain 2 refuses the
  previous epoch's domain 1 and accepts domain 2.
- Mutations caught: dropping the id check, keeping the previous epoch's
  admitted id on restart, and minting the admission with a fixed id.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test` passes.
- Host-test evidence only.

## Limits

- The ledger's domain id is per segment; `DetachTarget` also names the
  IOMMU unit. Binding the admission to one unit as well needs the proof
  bundle to carry the unit, which it does not yet.
- No admission is minted in the kernel; production DMA stays denied.
