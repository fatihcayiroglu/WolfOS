# ADR-0117: AMD-Vi exclusive unit ownership, non-wrapping generations and verified shutdown

Status: implemented and host-tested; wired into the AMD-Vi QEMU
acceptance smoke. No production driver loader consumes these paths
yet, so DMA stays denied. A token or an atomic counter alone is not a
proof of hardware isolation: they gate base publication and enable
ordering only.

## Context

ADR-0115/PR #459 bound AMD-Vi base-publication tokens to one unit and
one generation. Three gaps remained before any SMP or runtime
integration:

1. The gated enable's check-then-write was atomic only under a
   documented single-threaded boot-path precondition. Nothing enforced
   it, so a concurrent publish or revoke could land between the
   recheck and the CONTROL write.
2. Generations advanced with unchecked `fetch_add(1)`. A wrap would
   let a counter return to a previously minted value and resurrect a
   stale token.
3. Ungated enables remained callable in production builds:
   `enable_amdvi_unit_os`, `enable_vtd_unit_os`, and the set
   producers `enable_amdvi_units_os`/`enable_vtd_units_os`, which
   enabled against bases or root tables the caller only claimed were
   published. Frames were released after caller-side checks with no
   sealed proof of a verified shutdown.

## Decision

- **Exclusive ownership.** `claim_amdvi_unit(unit)` returns a unique,
  non-`Clone` `AmdViUnitOwner`. A second claim for the same aperture,
  under any segment, refuses with `UnitBusy` and never waits, so it is
  safe even from a context that interrupted the holder. Publish,
  gated enable, revoke and shutdown verification all take
  `&mut AmdViUnitOwner`. These operations are therefore serialized
  per unit by the borrow checker plus one runtime claim, on any number
  of CPUs, and not by a calling convention. Each claim mints a fresh
  owner epoch. Tokens record that epoch and are dead for every other
  owner, including a later owner of the same unit.
- **Non-wrapping counters.** Generations and owner epochs are minted
  in `1..=u64::MAX-1`. A mint at the limit refuses with
  `PublicationGenerationExhausted` and drives the counter to the
  terminal value `u64::MAX`, which no token carries. A refused mint
  therefore still kills the token minted at the limit. Revokes
  saturate. A counter never returns to a value it has left, so a
  token matches only while its unit still holds exactly the
  generation it was minted at. Slots are never freed in production,
  since freeing would restart the counters.
- **Failed publication cannot authorize.** The generation is minted
  after the quiescence check and before any base write. Every earlier
  token dies whatever happens next. The owner records that frames may
  be live, so a failed or interrupted publication yields no token and
  leaves the unit flagged.
- **Pinned frames until verified shutdown.** `verify_amdvi_unit_shutdown`
  is readback-only. It requires CONTROL equal to a restore target with
  IommuEn and every enable-class bit clear. Both engines must read
  stopped on two consecutive reads. The bases must equal the restore
  target and all four ring pointers must read zero. It returns a
  sealed `AmdViShutdownVerified`, revokes the tokens, and clears the
  live-frames record. If an owner is dropped while frames may be live
  and no shutdown was verified, the unit is poisoned
  (`UnitOwnershipPoisoned`) and can never be claimed, published or
  enabled again. The QEMU smoke releases its PMM frames only on the
  proof (`WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED`, ordered before
  `FRAMES_OK` by the validator).
- **Producers consume tokens.** `enable_amdvi_units_os` takes owners
  and tokens aligned with the declared set. A missing, reordered,
  foreign, stale or revoked token refuses the whole set with zero
  register accesses. Ownership, token currency and the live base
  readbacks are re-checked immediately before each unit's CONTROL
  write.
- **Ungated paths restricted.** `enable_amdvi_unit_os` is `cfg(test)`.
  `enable_vtd_units_os` is `cfg(test)`. `enable_vtd_unit_os` is
  restricted to `cfg(test)` and the `qemu-iommu-smoke` feature. No
  sealed VT-d root-table publication proof exists yet, so production
  builds have no VT-d `OsEnabledUnits` producer and DMA stays denied.
  The next VT-d step is a root-table token mirroring this ADR. IR
  work, per ADR-0116, follows the same owner pattern.

## Verification

- Host: `driver-security-tests` 129/129, up from 122. There are seven
  new scenarios:
  - Counter saturation.
  - Generation and epoch exhaustion.
  - Owner exclusivity and owner-bound tokens, including a token whose
    generation was forged to the current value.
  - Poison on drop.
  - Shutdown-proof refusals: bases, running engine, CONTROL, a single
    stopped sample, non-empty ring.
  - Producer token alignment.
  - 8-thread claim races and 6-thread claim/publish/enable/shutdown
    cycles.
- 40 repeated runs showed no flakes.
- Mutation check (12 + 2 hand mutants): every guard mutant is killed
  except two that are equivalent by construction:
  - The phase-two token re-check in the set producer: the owners stay
    exclusively borrowed for the call, so the token cannot change after
    phase zero.
  - The generation bump on claim: the owner epoch already kills older
    tokens.
- Kernel builds (default, `qemu-amdvi-smoke`, `qemu-iommu-smoke`):
  warning counts are unchanged from the base.
- QEMU acceptance: CI `build-and-boot` (AMD-Vi smoke) on the exact
  head.
