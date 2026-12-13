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
  per-gate proof tokens collected for one PCI location (tables
  examined/required, units enabled/declared, interrupt-remapping
  enabled/required, group devices isolated/checked for the segment,
  mappings validated/required), refused unless every pair covers fully
  and non-zero (re-validated again in `from_validated_runtime`); the
  domain attachment itself is proven structurally by the live ledger
  claim the bundle was collected from, not by a count. Note
  `from_validated_runtime` alone checks only those immutable counts —
  the live ledger/generation/domain recheck happens in
  `authorize_selected_driver`, which is the only sanctioned gate.
  That is not a bypass: permitting evidence must be wrapped in an
  `AuthorizationEvidence`, whose fields are private with no
  constructor, so no code outside `driver_security` can feed
  `authorize_native_driver` a permitting value (independent security
  review, 2026-12-12).
  Authorization additionally requires the bundle location to equal the
  bound device location AND a live `DmaDomain` lease for the bound
  segment with the bundle's domain, owned by the bound location — a
  bundle minted for one domain cannot authorize a device attached to
  another. Construction is sealed: `DmaProofBundle` lives in the
  private `dma_proof` child module of `driver_security` (only the
  bundle type is re-exported `pub(crate)` for inspection), its
  per-gate proof tokens and `collect` are `pub(super)` (visible only
  inside the `driver_security` subtree, the future
  hardware-validator home), and
  domain/segment/ledger-instance/lease-generation are derived from a
  live ledger claim at collect time — never caller-chosen.
  Authorization re-verifies ledger instance and lease generation
  live, so stale bundles die when a domain is re-claimed and foreign
  bundles die across ledgers. Remaining producer contract: subtree
  validators must mint gate tokens only after performing the real
  VT-d/AMD-Vi runtime operations; no production caller exists yet,
  so DMA stays denied. Do not wire a loader to bundles from any
  other source.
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
  Status 2026-12-13: exact-encoding audit readbacks exist in
  `iommu_backend` (`VtdContextTable::contains_second_level`,
  `AmdViDeviceTable::contains_translation`,
  `DmaPageTables::contains_mapping`, host-tested including tamper
  refusal) and are wired into both QEMU smokes before hardware use,
  so table/mapping programming is verified by readback, not assumed.
  Still deferred: OS unit/interrupt-remapping enablement readbacks,
  isolation-group audit, and the in-subtree validator that converts
  audits into gate tokens. No production caller exists; DMA denied.
  Status 2026-12-13 (later): the in-subtree validator now exists —
  `driver_security::dma_validator::{validate_vtd, validate_amdvi}`
  audits the root→context binding, context/DTE entry and every
  claimed mapping over live table structures and mints tokens from
  those readbacks (host-tested incl. unmap-refusal). Remaining
  deferred: honest `GateCounts` producers (OS unit/int-remap
  register readbacks, isolation-group audit from ACPI scopes plus
  hardware reads) and boot-path wiring. No production caller;
  Status 2026-12-13 (later still): unit-state readback decoders
  land — `VtdUnitState` (GSTS TE/RTPS) and
  `AmdViUnitState::event_log_enabled` (CONTROL bit 2), host-tested.
  These report *present* hardware state only; they do not prove OS
  enablement (firmware may have enabled first). A `GateCounts`
  producer must still perform the enable operations and count
  units whose readback transitions because of them. The counting
  half now lands: `count_vtd_os_enabled`/`count_amdvi_os_enabled`
  pair before/after snapshots by (segment, register_base) and
  count only disabled→enabled transitions (reverse/unpaired/
  duplicate fail closed), host-tested. Runtime enable writes
  with QEMU proof remain the deferred producer half.
  Status 2026-12-13 (DMAR): `acpi_tables::dmar_isolation_group`
  resolves which DMAR unit claims a PCI function in a segment
  (single-hop endpoint scopes only; sub-hierarchy presence blocks
  weaker outcomes as unresolvable from ACPI alone; include-all
  last; cross-unit contradictions return `AmbiguousDmarClaim`;
  malformed firmware fails closed) and enumerates the claiming
  unit's single-hop endpoint group with an explicit completeness
  flag, host-tested. ACPI membership is not isolation proof:
  per-member hardware context audits remain the deferred producer
  half.
  Status 2026-12-13 (IVRS): `acpi_tables::ivrs_isolation_group`
  is the AMD equivalent — per-segment Specific > All precedence
  over a shared entry scan (`contains_device` refactored onto it
  with identical behavior), cross-block contradictions return
  `AmbiguousIvrsClaim`, specifically listed requesters enumerated
  with the same completeness discipline. No production caller;
  DMA denied.
  Status 2026-12-13 (runtime enable): the runtime enable writes
  land — `enable_vtd_unit_os`/`enable_amdvi_unit_os` perform one
  unit's OS enable (accessor identity-bound to the declared unit,
  fresh disabled readback required — firmware-pre-enabled refuses
  without writing — then GCMD TE / CONTROL|IommuEn write and a
  bounded GSTS/CONTROL readback poll), and
  `enable_vtd_units_os`/`enable_amdvi_units_os` are the
  `GateCounts` units producers: completeness is derived from the
  ACPI `DeclaredUnits` itself (overflow and DMAR conflicting
  repeats refused; register bases deduplicated alone, since
  segment is a firmware claim), preflight snapshots of the
  complete set before any write, a fresh still-disabled snapshot
  immediately before each write, two-stable-readback polls, and a
  final verification sweep counted by the transition counters
  with complete coverage required (any partial failure returns no
  token); results mint as sealed `OsEnabledUnits` values that
  literal counts cannot imitate across modules. Both QEMU smokes
  now enable through the single-unit operations (live evidence is
  the PR's exact-head CI). Remaining deferred producers:
  interrupt-remapping enable readback, per-member isolation-group
  hardware audits, boot-path wiring (including `validate_*`
  consuming the sealed token).
  No production caller; DMA denied.
- Loader lifecycle consuming `SelectedDriver`; TPM-backed anchor
  provider; driver unload/crash recovery.
- Producer-discipline limits (independent review): `DiscoveredDevice::new`
  is a public pairing constructor whose correctness rests on the single
  production producer in `pci.rs` reading identity and location in one
  iteration, same trust class as the `DmaProofBundle::collect` seam
  above. Tokens are `Copy` within a boot; freshness is enforced against
  the anchor generation and ledger generations, not by consumption.
