# ADR-0159: The driver supervisor loads and restarts only from a sealed admission

Status: Proposed (draft PR, stacked on ADR-0158)

## Context

`authorize_selected_driver` runs every driver gate from typed evidence:
the verified package, the release anchor's generation, live resource
leases owned by the bound function, and a DMA proof bundle for that exact
function. It returned only the plain `SelectedDriver` triple.

ADR-0146's supervisor did not use it. `DriverInstance::load(device,
driver_id, evidence, now)` and `restart(evidence, now)` took an
`AuthorizationEvidence` value (a `Copy` struct of flags that any module
under `driver_security` can build) plus a device and driver id the caller
chose. Nothing tied the evidence to that device or driver, and one value
could be reused for every restart. That is caller-asserted evidence on the
load and crash-recovery path.

## Decision

1. `admit_selected_driver` runs the same gates as
   `authorize_selected_driver` (one shared private function) and returns a
   sealed `DriverAdmission`: `#[must_use]`, not `Clone` or `Copy`, no
   public constructor. It names the bound PCI function, the selected
   driver and the evidence the gates produced.
2. `DriverInstance::load(admission, now)` takes the device and driver id
   from the admission and consumes it. The evidence is checked again with
   `authorize_native_driver` as defence in depth.
3. `restart(admission, now)` needs a fresh admission for the same PCI
   function and driver id, else `AdmissionForeign`. A restart therefore
   re-runs package verification, the anchor freshness check, the lease
   checks and the DMA proof check for the new epoch.
4. `authorize_selected_driver` keeps its signature and behaviour.

## Sources for the encodings

No hardware encoding. Software state on top of ADR-0146 and the existing
authorization gates.

## Evidence

- Host tests: 252 pass. The end-to-end authorization test now also mints
  an admission from a verified, signed test package and loads a
  supervisor instance from it, and shows admission is refused without the
  DMA domain lease or without a DMA proof bundle. A new lifecycle test
  shows a restart admission for another PCI function or another driver
  is refused and leaves the instance stopped. The lifecycle tests use a
  `cfg(test)` admission fixture and keep their assertions.
- Mutations caught: dropping either restart binding check, dropping the
  load-time evidence check, ignoring the admission's location in `load`,
  and minting the admission for another location.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test` passes.
- Host-test evidence only. Test-only keys appear only in host tests.

## Limits

- Production registries and trusted keys stay empty and
  `native_binding_available()` stays false, so no admission is minted in
  the kernel and no driver loads.
- An admission is not time-limited; it is consumed on use and its
  release anchor generation is checked when minted, not when consumed.
