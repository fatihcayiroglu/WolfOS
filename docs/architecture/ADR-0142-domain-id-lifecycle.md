# ADR-0142: Domain ids return only after every mapping is revoked

## Status

Accepted. Host tests and the VT-d QEMU smoke (`make qemu-iommu-smoke`).
Emulator only; no physical hardware claim.

## Context

A VT-d IOTLB entry is tagged with its domain id. If a domain id is
handed to a second device while the first domain still has a mapping
that was never revoked and flushed, the second device can inherit a
stale translation into the first device's memory. Until now a caller
picked the domain id as a plain number, and nothing tracked when an id
was safe to reuse.

## Decision

- `DomainIdAllocator<N>` owns ids `first_id .. first_id + N` of one
  IOMMU unit (id 0 is never handed out; the range must fit in `u16`).
  Each allocator instance has a unique identity.
- `allocate` returns a `DomainIdLease` (neither `Clone` nor `Copy`)
  naming the allocator, unit and id. `DmaDomain::new` now takes the
  lease instead of a number and a unit base, so the domain's id and
  unit (ADR-0141) both come from the allocator.
- `DmaDomain::retire(self)` returns a `RetiredDomainId` only when no
  mapping slot is in use: pending, active, failed or revoked-but-not-yet
  flushed all count as outstanding. A mapping slot is cleared only by a
  revoke completed with sealed flush evidence (ADR-0140), so a retired
  id has no IOTLB entries this domain published. A refused retire hands
  the domain back unchanged.
- `release` accepts a retired id only from the allocator instance and
  unit that leased it. A domain dropped without retiring keeps its id
  leased forever: the leak is deliberate, because the id may still tag
  IOTLB entries.
- The VT-d smoke leases domain 1 from an allocator for the DMAR-resolved
  unit, shows no id is free while it is leased, retires the domain after
  the revocation, releases it and leases the same id again. It prints
  `WOLFOS_QEMU_IOMMU_DOMAIN_RETIRED domain=1 unit=… outstanding=0 released=1 released_only_after_revoke=1`
  after the stale-translation proof; the validator requires it once, in
  that order, with the detected unit base.
- Mutations: letting `retire` ignore non-active slots, or `release`
  ignore the allocator identity, each fail a host test. The release
  check that the slot is still leased cannot be reached through the
  safe API (each lease is retired at most once) and is kept as defence
  in depth.

## Consequences

- A domain id can no longer move to another device while the old
  domain may still have IOTLB entries.
- Still open: the allocator's `unit_base` is not yet a sealed DMAR or
  IVRS claim; context-cache invalidation on reuse of an id for a new
  context entry is the caller's job; the allocator is per unit and not
  yet a kernel-wide service. Production DMA stays denied.
