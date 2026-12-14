# ADR-0121: Group peers are held quiesced in the resource ledger for the life of the DMA domain

Status: Accepted (host-tested; no production caller)
Date: 2026-12-14
Builds on: ADR-0120 (measured isolation-group audit)

## Context

ADR-0120 measures the isolation group at validation time: every member
other than the target must read Bus Master Enable clear. That is a
point-in-time readback. Nothing stopped another driver from claiming a
group peer after the bundle was minted and enabling bus mastering on
it, which would let the peer share the target's translation.

## Decision

1. `HardwareResource` gains `QuiescedFunction { segment, bus, device,
   function }`: the claim's owner holds that other PCI function of its
   group quiesced.
2. The ledger enforces it:
   - the held function must be a valid location in the owner's segment
     and not the owner itself;
   - a function that already has any claim cannot be held, and two
     owners cannot hold the same function;
   - while a function is held, no claim may be made *by* that function;
   - a hold cannot be released while its owner still holds a
     `DmaDomain` claim. Releasing the domain first stales every bundle
     bound to it, so a peer is only freed after DMA authority is gone.
3. `validate_vtd` / `validate_amdvi` refuse unless the lease owner holds
   every other member of the audited group (`holds_quiesced`), in the
   same ledger as the domain lease.

## Limits

- The ledger guards claims made through the ledger. A driver path that
  touches a device without a ledger claim is outside this guarantee;
  loader wiring must route every bind through the ledger.
- The ledger is still caller-serialized (no internal lock), as before.
- Hardware or firmware (SMM) re-enabling bus mastering is not detected.
- Production DMA stays denied: no production caller of `validate_*`,
  no production config reader, no ACS path audit, interrupt-remapping
  counts still caller-supplied.

## Verification

- Host suite: 144/144 (base 143), 30 repeats with 0 failures.
- New ledger test covers malformed, self and cross-segment holds,
  holding a function that already claims, double holds, claims by a
  held function, release refused under a live domain and allowed after
  it, and holds that another owner's domain does not pin.
- Validator tests: a quiet readback without the hold, and a hold on the
  wrong peer, both refuse; adding the right hold mints; the hold cannot
  be released under the live domain.
- Mutation check: 12 mutants of the ledger rules, the validator check
  and the peer iterator; all 12 killed (one after adding the
  holder-identity assertion).
- Kernel builds (default, qemu-amdvi-smoke, qemu-iommu-smoke): 0
  errors, warnings unchanged (366/298/296). `make test` exits 0.
