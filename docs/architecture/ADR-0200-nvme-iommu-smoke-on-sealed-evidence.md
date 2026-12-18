# ADR-0200: The NVMe-behind-VT-d smoke runs on sealed invalidation evidence

Status: Accepted (draft PR; QEMU evidence from CI only; no physical
hardware evidence)

## Context

PR #407 added `nvme-iommu-smoke`: the native NVMe driver core running
behind an Intel VT-d domain. It was written against the older ledger API,
where the smoke itself told `DmaDomain` that an invalidation had
completed (`InvalidationRequest` passed back as evidence) and drove the
unit's registers and invalidation queue by hand. Since then the base gained
the sealed path: the ledger records a mapping only on evidence that a
unit-owning producer returns (ADR-0171/0172), domains are bound to the
endpoint the DMAR resolution assigns (ADR-0143), and table frames return
only with the domain id's release receipt. In the integration candidate
(#549) the smoke therefore no longer compiled. Removing its CI step was
rejected: the coverage must be kept, not dropped.

## Decision

- ACPI discovery records the DMAR resolution of the NVMe function
  (`dmar_translated_endpoint`, named or through INCLUDE_PCI_ALL) once on
  the BSP; the smoke fails closed if none was recorded or if the endpoint
  is not on the recorded unit.
- The smoke uses only the sealed API: `DomainIdAllocator`, `DmaDomain`
  bound to that endpoint, `PinnedTableFrames` with `DmaPageTables::pinned`,
  `claim_vtd_unit`, `publish_and_verify_vtd_root_table`,
  `enable_vtd_unit_os_after_root_verified`, `flush_vtd_domain_iotlb`
  before interrupt remapping, `enable_vtd_interrupt_remapping`,
  `enable_vtd_translation_under_ir`, `flush_vtd_domain_iotlb_queued`,
  `detach_vtd_domain_queued`, `disable_vtd_translation_under_ir`,
  `disable_vtd_interrupt_remapping` and `verify_vtd_unit_shutdown`.
  Its own register code is reduced to reads, fault-record handling and
  turning translation off before remapping exists, which refuses to run if
  queued invalidation or remapping is on.
- Order: each frame is published through the register producer (VT-d
  allows it before queued invalidation exists; translation goes on with the
  first, only with the root-verified token). The gate must then show
  interrupt remapping as the one missing property. Translation goes off,
  remapping comes on (one global interrupt-entry invalidation), translation
  comes back under it and the gate must permit DMA. Every later
  invalidation, each revocation and the detach, is queued.
- The ISOLATION counts in `scripts/nvme_iommu_smoke.py` change to match,
  and stay exact: `iotlb_queued=8 iotlb_register=8 iec_queued=1` (was
  `9 / 0 / 2`). The change is forced by the sealed API (it does not queue
  an IEC on remapping disable, and it requires remapping to be enabled with
  translation off), not chosen to make the check pass. The validator tests
  reject each neighbouring value.
- Table frames are released only after the unit is shut down, the domain
  detached and the id's receipt obtained. On any failure the device stops
  mastering first; frames the unit might still reach are kept, never freed.

## Consequences

- No caller-asserted invalidation evidence remains in the smoke.
- Production DMA stays denied: this is a QEMU proof under an empty
  interrupt-remapping table, not hardware evidence, and admission still
  requires `DmaIsolationEvidence` from a sealed producer on real hardware.
- Until CI runs the step on the exact candidate commit, the new order is
  verified only by compilation and host tests; no local QEMU exists in the
  working environment.
