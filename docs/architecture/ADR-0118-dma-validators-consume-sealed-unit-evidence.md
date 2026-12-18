# ADR-0118: DMA validators consume sealed unit-enable evidence

Status: Accepted (host-tested; no production caller)
Date: 2026-12-14
Builds on: ADR-0115 (typed authorization evidence), ADR-0117 (AMD-Vi exclusive unit ownership)

## Context

`validate_vtd` / `validate_amdvi` minted a `UnitEnableProof` from
`GateCounts.units_enabled` / `units_declared`: a plain pair of `u32`
arguments. The runtime producers (`enable_vtd_units_os`,
`enable_amdvi_units_os`) already returned a sealed `OsEnabledUnits`
token, but nothing at the validator boundary required it, so a caller
could pass `1, 1` and fabricate the unit-enable gate. The token also
carried no binding: one minted for an AMD-Vi unit in segment 0 could
vouch for a VT-d claim in segment 2, and it stayed "valid" after the
unit's bases were revoked or its owner dropped.

## Decision

1. `GateCounts` loses `units_enabled` / `units_declared`. Both
   validators take `&OsEnabledUnits` and mint `UnitEnableProof` only
   from `enabled()` / `declared()` of that token.
2. `OsEnabledUnits` now records the producing backend family and the
   segments of the declared units it covered. A validator refuses a
   token whose family is not its own, or that does not cover the
   ledger claim's segment.
3. AMD-Vi tokens record, per unit, the owner slot, owner epoch and
   publication generation current at enable. `is_current()` requires
   every unit to still be owned, unpoisoned, under the same epoch and
   at the same generation. Revocation, re-publication, verified
   shutdown, owner drop and poisoning all make the token stale, and a
   later owner of the same unit cannot revive it (epochs and
   generations never repeat, ADR-0117). Validators refuse stale
   tokens.
4. VT-d has no revocation channel yet and its producer is host-test
   only, so a VT-d token cannot exist in a production build;
   `is_current()` returns true for it. This is recorded as a gap, not
   a guarantee: the VT-d root-table ownership token is the next step.

`is_current()` reads the OS's own ownership state; it is not a
hardware readback and is not, by itself, proof of isolation.

## Still blocking production DMA

- Interrupt-remapping and isolation-group counts remain
  caller-supplied `GateCounts` fields with no measured producer.
- No production caller of `validate_*` exists; DMA stays denied
  (`DmaIsolationEvidence::denies_all()` at `admit_discovered`).
- VT-d ownership/revocation token (see 4).

## Verification

- Host suite: 130/130 (base 129). New refusal cases: wrong family,
  uncovered segment, stale token and incomplete counts for VT-d;
  stale, VT-d-family and other-segment tokens for AMD-Vi; each
  validator still mints with the current token on the same audit.
- `amdvi_set_producer_token_is_bound_and_goes_stale_with_its_owner`
  drives the real AMD-Vi set producer and checks staleness after
  revoke, re-publish, verified shutdown and owner drop.
- Mutation check: deleting any one of the three new validator
  guards (family, segment, currency) fails 2 tests.
- Kernel builds (default, qemu-amdvi-smoke, qemu-iommu-smoke):
  0 errors; warnings 366/298/296 (base 368/300/298). `make test`
  exits 0. QEMU runtime acceptance is CI's.
