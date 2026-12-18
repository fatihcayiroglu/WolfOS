# ADR-0119: VT-d root-table ownership and publication token

Status: Accepted (host-tested; QEMU acceptance via CI)
Date: 2026-12-14
Builds on: ADR-0116 (VT-d IR definitions), ADR-0117 (AMD-Vi exclusive unit ownership), ADR-0118 (validators consume sealed unit evidence)

## Context

After ADR-0117/0118 the AMD-Vi enable path was owner-gated and its
`OsEnabledUnits` went stale on revoke, shutdown or owner drop. VT-d
had none of that: `enable_vtd_unit_os` wrote GCMD TE against
whatever RTADDR held, the QEMU smoke published RTADDR by hand, and a
VT-d `OsEnabledUnits` was treated as always current.

## Decision

1. The AMD-Vi ownership statics become a `UnitOwnershipTable` type
   (slots keyed by register base, owner flag, owner epochs,
   publication generations, poison; counters never wrap). AMD-Vi and
   VT-d each get their own static table, so a token of one family is
   never checked against the other's state. AMD-Vi behaviour is
   unchanged.
2. `VtdUnitOwner` / `claim_vtd_unit`: exclusive, epoch-stamped,
   poisoning on drop while a root may be live (same rules as AMD-Vi).
3. `publish_and_verify_vtd_root_table` mints `VtdRootTableVerified`:
   - Before any register access: zero poll budget, a zero,
     unaligned or out-of-width root address, an unbound owner or
     accessor all refuse.
   - GSTS must read fully idle (every bit clear). RTPS clear makes
     SRTP completion an observed transition. Refusing any other set
     bit makes the one-command GCMD writes state-preserving without
     depending on a persistent-bit mask that has not been verified
     against the specification (the Intel specification host is not
     reachable from this environment; see the handoff).
   - The generation is minted and the owner marked possibly-live
     before the first write.
   - RTADDR write, GCMD SRTP alone, RTPS on two consecutive reads
     with TE clear, RTADDR readback, global context-cache
     invalidation (CCMD ICC|global, the encodings the VT-d smoke has
     run in CI since ADR-0116) to completion, and GSTS showing only
     RTPS.
   - A unit whose RTPS is already latched cannot be re-published
     (the completion could not be observed); this fails closed.
4. `enable_vtd_unit_os_after_root_verified` and
   `enable_vtd_units_os_verified` re-check owner, token generation,
   RTADDR readback and GSTS == RTPS immediately before each TE write.
   Stale or foreign tokens refuse with zero register accesses. The set
   producer records per-unit owner epoch and root generation in
   `OsEnabledUnits`.
5. `verify_vtd_unit_shutdown` requires TE clear and no status bit
   other than RTPS on two consecutive reads. It then revokes the root
   token and clears the live-root mark. With TE clear VT-d passes DMA
   through untranslated, so bus mastering must already be off: this
   proves the tables are no longer walked, not that devices are
   isolated.
6. `OsEnabledUnits::is_current` uses the matching family's table and
   requires a binding for every covered unit. The ungated host-test
   producers yield results that are never current. `enable_vtd_unit_os`
   is now `cfg(test)` only; the VT-d QEMU smoke claims an owner,
   publishes through the token, enables through the gated path, and
   ends with `WOLFOS_QEMU_IOMMU_SHUTDOWN_VERIFIED`, which the validator
   requires exactly once after the DMA isolation proof.

## Not done / still blocking

- IOTLB invalidation stays with the caller's domain invalidation flow.
  Global IOTLB invalidation after SRTP is not issued by the publish
  step.
- Interrupt remapping (IRTA/IRTE layout, SIRTP/IRE) remains blocked on
  verified specification text. No speculative writes.
- IR and isolation-group counts are still caller-supplied; there is
  no production caller and DMA stays denied.

## Verification

- Host suite 135/135; 30 repeats, 0 failures.
- New tests cover publication refusals and readbacks, gated enable,
  shutdown proof, the set producer's binding and staleness, and the
  separation of the two families' tables.
- Mutation check: 19 guard mutants. 18 killed. One is equivalent:
  `binding_count != 0` in `bindings_current`, because producers
  already refuse empty sets.
- Kernel builds default / qemu-amdvi-smoke / qemu-iommu-smoke:
  0 errors, warnings 366/298/296 (equal to base).
- `make test` exits 0. Validator tests 15/15.
