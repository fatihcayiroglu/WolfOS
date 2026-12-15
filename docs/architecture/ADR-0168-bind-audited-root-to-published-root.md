# ADR-0168: Bind the audited root to the published root

Status: Proposed (draft PR, stacked on ADR-0167)

## Context

ADR-0167 made the DMA validator prove that a table set maps exactly
the claimed set. It still audited whatever root the caller handed in.
Nothing tied that root to the one the IOMMU actually walks: a caller
could audit a clean table set while the unit translated through
another one. `dma_validator.rs` recorded this as the live-table
precondition, left to the caller.

The enable producers already know the answer. The verified VT-d
producer (`enable_vtd_units_os_verified`) takes a
`VtdRootTableVerified` token per unit, minted only after
`publish_and_verify_vtd_root_table` wrote RTADDR and read it back. The
AMD-Vi producer takes an `AmdViBasesVerified` token per unit, minted
only after the device table base register was written and read back.
The units token did not keep those addresses.

## Decision

1. `OsEnabledUnits` records one translation root per enabled unit:
   the VT-d root table address from the unit's verified root token, or
   the AMD-Vi device table base from its verified bases token.
   `translation_root_of(segment, register_base)` returns it, and
   returns `None` for a unit the token does not cover or for a token
   from the ungated VT-d producer, which has no verified root and so
   records none.
2. The validator's `collect` takes the root it audited:
   `validate_vtd` passes the root table page's physical address and
   `validate_amdvi` passes the device table's register value. After
   the group audit names the translating unit (segment and register
   base), `collect` refuses unless the token's recorded root for that
   unit equals it. The existing currency check on the units token
   (owner epoch and publication generation unchanged) says the
   publication is still in force.

No register is read or written that was not already; no encoding is
new. The values compared are the ones the existing publish paths
wrote and read back.

## Evidence

- Host tests: 289 pass (new cases in existing tests).
  - Producers: the verified VT-d set records each unit's root under
    its own register base, and nothing for another base or segment;
    the ungated producer records none; the AMD-Vi producer records the
    device table base and nothing for another unit or segment.
  - Validator, VT-d: another root, a token with no recorded roots, and
    a root recorded only for a unit with the same register base in
    another segment all refuse; a two-unit token with the right root
    on the translating unit, and a matching two-unit remap token,
    passes.
  - Validator, AMD-Vi: another device table, or none recorded, refuses.
- Mutations: 11 of 11 caught (the `roots_recorded` guard, each half of
  the unit match, each producer's recording and flag, the comparison,
  and each validator's audited root).
- Kernel builds: 357 / 288 / 290 / 288 / 326 warnings, unchanged.
  `make test` passes.
- No QEMU change: the validator still has no production caller.

## Limits

- Only the root is bound. That the lower-level pages (context tables,
  second-level and I/O page tables) are the pinned frames their
  physical addresses name is still a caller precondition.
- Production DMA stays denied: AMD-Vi has no interrupt-remapping
  producer, and nothing calls the validator outside host tests.
- Host tests only; no emulator or physical-hardware evidence.
