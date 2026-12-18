# ADR-0141: A DMA domain is bound to its device's IOMMU unit

## Status

Accepted. Host tests and the VT-d QEMU smoke (`make qemu-iommu-smoke`).
Emulator only; no physical hardware claim.

## Context

ADR-0140 made invalidation completion require a sealed VT-d domain
IOTLB flush minted for the exact pending request. The evidence named
the unit it was issued on, but `DmaDomain` did not know which unit
translates its device. On a platform with several DMAR units, a flush
on unit A could have completed a mapping that unit B translates, and
unit B could still hold a stale IOTLB entry.

## Decision

- `DmaDomain::new` takes `unit_base`: the register base of the IOMMU
  unit whose firmware scope covers the device. Zero or an unaligned
  base is refused (`DmaError::InvalidUnit`).
- Every `InvalidationRequest` carries that `unit_base`.
- `flush_vtd_domain_iotlb` refuses, before any register write, a request
  whose unit is not the owned unit (and still refuses an accessor for
  another aperture).
- `record_invalidation_complete` refuses evidence whose unit is not the
  domain's unit, even for the exact pending request. The mapping stays
  pending, not active and not failed.
- The VT-d smoke binds its domain to the unit the boot path resolved
  from the DMAR scope for the EDU endpoint. The evidence line gains
  `unit=…`, and the validator requires it to equal the detected unit
  base (`0xfed90000` on q35).
- Mutation checks: dropping the producer's request-unit check, or the
  ledger's evidence-unit check, each fail a host test.

## Consequences

- A flush on the wrong IOMMU unit can no longer complete a mapping.
- Not yet sealed: the `unit_base` passed to `DmaDomain::new` is still a
  plain number. A later step should take it from the DMAR or IVRS
  group resolution as a sealed claim, so a caller cannot name an
  arbitrary unit. Still open from ADR-0140: page-table ordering, DR/DW
  drain, queued-invalidation units and an AMD-Vi producer. Production
  DMA stays denied.
