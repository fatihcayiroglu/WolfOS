# ADR-0143: DMA domains bind to a firmware-resolved endpoint

Status: Proposed (draft PR, stacked on ADR-0142)

## Context

ADR-0141 bound each `DmaDomain` to an IOMMU unit, and ADR-0142 made the
domain id a lease from a per-unit `DomainIdAllocator`. Both left an open
gap: the unit base and the PCI function were still values the caller
named. A caller could build a domain for device X with a lease from a
unit that does not translate X, and every later check (request unit,
flush evidence unit) would agree with that wrong choice.

The VT-d QEMU smoke also picked its unit with a hand-rolled scope loop
over DMAR unit 0, separate from `dmar_isolation_group`, the resolver
that already handles endpoint versus include-all claims and refuses
ambiguous ones.

## Decision

- `acpi_tables::TranslatedEndpoint` (private fields) names one PCI
  function and the register base of the unit that translates it, plus
  whether that came from an explicit endpoint scope or an include-all
  unit.
- It is minted only by `dmar_translated_endpoint`, built on
  `dmar_isolation_group`. Ambiguous or malformed DMAR data stays an
  error; a device no unit claims is the new `TableError::UnclaimedDevice`
  rather than a silent default; a claiming unit with a zero or
  unaligned register base is refused even when the units did not come
  from the parser.
- `DmaDomain::new(&TranslatedEndpoint, DomainIdLease, width)` takes the
  device from the endpoint and refuses (`InvalidUnit`) a lease whose
  unit is not the resolved one.
- The VT-d smoke resolves the EDU function through the resolver,
  accepts only an endpoint claim (not include-all), threads the
  endpoint through `verify`, `program_root_and_invalidate` and
  `verify_mapping_revocation`, takes the register window from it, and
  checks the owned unit matches before building the domain. It prints
  `WOLFOS_QEMU_IOMMU_ENDPOINT_RESOLVED device=… unit=… claim=endpoint
  source=dmar`; the script requires it exactly once, on the detected
  unit, for the programmed device, before any programming or DMA line.

## Evidence

- Host tests: 206 pass. New tests cover endpoint, include-all, other
  segment, unclaimed, ambiguous, invalid BDF and bad register base
  resolution, and a lease/endpoint unit mismatch in both directions.
- Mutations that each fail a test: dropping the lease/endpoint unit
  check; dropping the resolver's base check; reporting an unclaimed
  device as `InvalidDmar`; dropping the script's ordering check;
  dropping the script's device match.
- Script check against the real serial of CI run 49337057419 (the
  previous head): it fails without the new line and passes with it
  inserted after the DMAR unit line, as the kernel now prints it. The
  real QEMU run of this head is the CI run on the PR.
- Kernel builds: warnings unchanged (363 default, 294 VT-d smoke, 296
  AMD-Vi smoke). `make test` passes.

## Limits

- This removes caller-named units, not forged firmware. `Sdt` and
  `DmarUnit` are still constructible inside the crate, and the DMAR
  table itself is a firmware assertion, not isolation proof
  (`group_complete`, ACS and topology checks still decide isolation).
- No IVRS resolver yet, so AMD-Vi domains cannot be built this way.
- Production still builds no DMA domain; production DMA stays denied.
- QEMU only; no physical-hardware claim.
