# ADR-0162: The supervisor re-reads the release anchor before using an admission

Status: Proposed (draft PR, stacked on ADR-0161)

## Context

`admit_selected_driver` checks that the authenticated release anchor is
still at the generation the release token was minted for, but only when
the admission is minted. A `DriverAdmission` (ADR-0159) held across a
release commit, for example one minted before a newer driver release
advanced the floor, could still load or restart the older release. That
is a rollback window between admission and use.

## Decision

1. `DriverAdmission` records the anchor generation it was minted against
   (`release_generation`, from the `ReleaseAuthorization` the gates
   accepted).
2. `DriverInstance::load` and `restart` take the release store and read
   the driver's anchor before starting the epoch. A different generation
   refuses with `Unauthorized(RollbackUnverified)`; a store error refuses
   with that error. The instance stays where it was.

## Sources for the encodings

No hardware encoding. The anchor and store are ADR-0105's release journal.

## Evidence

- Host tests: 254 pass. The end-to-end test mints two admissions, advances
  the test store's anchor, and shows the first is refused at load; with
  the anchor back, the second loads. A new lifecycle test refuses a load
  with an advanced anchor and restarts with an older or newer anchor, and
  keeps the instance stopped.
- Mutations caught: dropping the check at load, dropping it at restart,
  and turning the equality into either one-sided comparison. One
  equivalent survivor: minting with the constant 1, which is the test
  token's own generation.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test` passes.
- Host-test evidence only.

## Limits

- The anchor is only as strong as the store behind it. TPM-backed
  anti-rollback (checkpoint 111) is still blocked, so no production store
  exists and no admission is minted in the kernel.
