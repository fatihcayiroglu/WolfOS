# ADR-0115: Typed authorization evidence and DMA evidence from runtime state

Status: typed evidence implemented and host-tested; detection-to-evidence
wiring implemented in the boot path; no proof-bundle producer exists in
production yet, so DMA stays denied and nothing binds.

## Decision

- `authorize_selected_driver` no longer accepts caller-asserted booleans.
  It consumes typed evidence bound to one device: a `DeviceBinding`
  (verified package + one `DiscoveredDevice` record pairing the exact
  PCI identity with the segment/BDF it was read from, minted only when
  the signed manifest hardware equals the discovered identity), a
  `VerifiedDriverPackage` (integrity and signature inherent in its only
  constructor), a `driver_release::ReleaseAuthorization` token (private
  fields; only constructor checks/advances the authenticated anchor for
  that exact package and binds driver ID, release sequence and manifest
  digest; authorization re-reads the anchor and refuses tokens minted
  at an older generation), live `ResourceLedger` leases verified
  against the issuing ledger instance (leases carry its unique ID, so
  cross-ledger copies never satisfy ownership) and owned by the bound
  location, and a DMA proof (below). The registry
  entry's full manifest must also equal the package manifest. Replayed
  tokens, foreign packages, stale/released leases and other-location
  proofs all fail closed. See ADR-0112 for the gate ordering.
- DMA evidence is generated from actual IOMMU runtime state, never from
  ACPI discovery alone. `iommu_detect::detect` now returns its structured
  `IommuDetection` counters; the boot path copies them into
  `DmaRuntimeFacts` and calls `DmaIsolationEvidence::from_detection_facts`.
  Detection only probes register windows read-only — it validates no
  remapping table, enables no unit or interrupt remapping, proves no
  isolation group, attaches no domain and validates no mapping — and
  firmware-enabled units are firmware state, not OS enablement. The
  producer therefore always yields denying evidence today and reports
  the first missing gate (`detection_not_ready`, `units_incomplete`, or
  `remapping_table_not_validated`), logged as `WOLFOS_DMA_EVIDENCE` with
  `permits_dma=0 dma=0`.
- The only path to permitting DMA evidence is
  `DmaIsolationEvidence::from_validated_runtime` over a `DmaProofBundle`:
  private-field runtime counts collected for one PCI location (tables
  examined/required, units enabled/declared, interrupt-remapping
  enabled/required, group devices isolated/checked, domains attached,
  mappings validated/required), refused unless every pair covers fully
  and non-zero (re-validated again in `from_validated_runtime`).
  Authorization additionally requires the bundle location to equal the
  bound device location AND a live `DmaDomain` lease for the bound
  segment with the bundle's domain, owned by the bound location — a
  bundle minted for one domain cannot authorize a device attached to
  another. Known pre-wiring limitation (independent security review):
  `DmaProofBundle::collect` is the designated producer seam and has no
  production caller; its counts are caller-supplied until the hardware
  validator stage wires real runtime actions into it. Do not wire a
  loader to bundles from any other source.
- PCI header-type validation precedes subsystem interpretation: only
  type-0 headers carry subsystem vendor/device at config offset 0x2C.
  Discovery masks the multifunction bit, skips identity capture for
  non-type-0 functions (`WOLFOS_GPU_IDENTITY_SKIP ... stored=0`), and
  counts those functions as skipped enumeration entries — never as
  stored identities and never as `enumeration=complete` — without
  inventing an identity from bridge registers.

## Evidence

- Host: `cargo test --bin driver-security-tests --target <rustc host>`
  (92 tests) covers typed authorization happy path, binding refusal for
  foreign tuples/locations, stale-lease and empty-lease refusal,
  absent/foreign DMA proof refusal, ambiguous-registry refusal, proof
  bundle count-pair rejection, and detection-facts denial at every
  readiness level including firmware-enabled units.
- Boot: `WOLFOS_DMA_EVIDENCE` + `WOLFOS_GPU_IDENTITY_SKIP` serial lines
  are pending exact-head CI evidence; emulator lines are plumbing
  evidence only, never physical isolation evidence.

## Deferred

- Production proof-bundle producers (table validation, unit/interrupt
  remapping enablement, isolation-group proof from ACPI scopes plus
  hardware reads, domain attach, mapping validation) per backend.
- Loader lifecycle consuming `SelectedDriver`; TPM-backed anchor
  provider; driver unload/crash recovery.
- Producer-discipline limits (independent review): `DiscoveredDevice::new`
  is a public pairing constructor whose correctness rests on the single
  production producer in `pci.rs` reading identity and location in one
  iteration, same trust class as the `DmaProofBundle::collect` seam
  above. Tokens are `Copy` within a boot; freshness is enforced against
  the anchor generation and ledger generations, not by consumption.
