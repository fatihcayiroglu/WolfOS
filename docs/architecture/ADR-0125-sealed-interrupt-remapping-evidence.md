# ADR-0125: Sealed interrupt-remapping evidence replaces caller gate counts

## Status

Accepted. Host-tested only; no production caller yet. Production DMA
stays denied: nothing in the kernel mints this evidence outside the
QEMU acceptance path, and AMD-Vi has no interrupt-remapping producer,
so AMD-Vi DMA authorization always refuses.

## Context

Bedo's P2 direction asks for sealed `OsEnabledUnits` and
interrupt-remapping evidence in `validate_*`, replacing the
caller-supplied `GateCounts`. Until this change the DMA validators
took the number of units with IR enabled as plain integers, so any
caller could claim IR was on. ADR-0123 gave each VT-d IR enable a
`VtdIrEnabled` token, and ADR-0124 used it for a present IRTE, but
the validators never consumed it.

A second problem showed up while binding evidence to tokens: the IR
generation lived in each `VtdUnitOwner`. A unit released and claimed
again started a fresh owner at generation 0, and disable did not
advance the generation once it reached the limit, so a token minted
at the limit kept matching after shutdown.

## Decision

- `UnitOwnershipTable` keeps an IR generation per unit slot
  (`ir_generations`), next to the owner epoch. Enable mints a new
  generation from it (the existing refusal at the limit stays);
  disable and release always advance it, saturating at `u64::MAX`,
  so a token is dead after its unit's shutdown whatever its value.
  `VtdUnitOwner` no longer holds a private copy.
- `OsRemappedInterrupts` (fields private, no public constructor
  outside host tests) is minted only by
  `vtd_interrupt_remapping_evidence(owners, platforms, tokens,
  declared)`:
  1. The declared VT-d set is materialised; it must be non-empty and
     every slice must have exactly one entry per declared unit, in
     declared order.
  2. With no register access, each owner must bind its unit and each
     token its owner (live, same epoch, current IR generation). A bad
     token anywhere refuses before any unit is read.
  3. Each unit's live registers are re-checked against its token
     (GSTS QIES/IRTPS/IRES, IRTA, IQA), counting units remapped.
  4. Every binding (slot, epoch, IR generation) must still be
     current; this repeats step 2's check after the register reads
     so a revoke that lands between units is not missed. On a single
     host thread it cannot fail after step 3 passed, which is why the
     mutation run reports it as surviving.
- `is_current()` re-reads only the ownership table (not registers):
  VT-d family, at least one unit, every binding current.
- `covers_same_units(&OsEnabledUnits)` requires the same number of
  units and a match on base and segment in both directions, so a
  repeated unit on one side cannot stand in for a missing one.
- `validate_vtd` / `validate_amdvi` take `&OsRemappedInterrupts`
  instead of `GateCounts`. They refuse unless the evidence is the
  validator's family, declares the same set as the translation
  evidence, covers the same units, and is current; only then does
  `InterruptRemapProof::validate(remapped, declared)` run.

## Consequences

- No caller can assert IR with numbers any more; the only producer
  needs live owners, live tokens and a live register re-check.
- AMD-Vi validation refuses everything until an AMD-Vi IR producer
  exists, built only from verified AMD documentation.
- Evidence is a snapshot plus a cheap currency check; it is not a
  proof of hardware isolation by itself. The validators still need
  the translation evidence, group audit and ledger gates.
- Host tests: 167 pass (5 warnings, unchanged). A 17-mutant run over
  the producer, the ownership table and the validator kills 16; the
  survivor is step 4 above.
