# ADR-0171: The DMA validator requires tables pinned for the validated domain

Status: Proposed (draft PR, stacked on ADR-0170)

## Context

ADR-0170 lets a domain's page-table frames be held until that domain's
id is released with detach evidence. Nothing yet made the validator
care: it would audit and mint a proof over tables whose frames anyone
could free a moment later, or over tables pinned for a different
domain, so the pin only helped callers that chose to use it.

## Decision

1. `PinnedTableFrames::pages_mut` now lends a `PinnedPages` value: the
   pages, the frames behind them and the domain they are pinned for.
   `page_addresses` gives the pages' own addresses.
2. `DmaPageTables::pinned(format, device, &mut PinnedPages, width)`
   builds tables over those pages and records the domain
   (`pinned_for`). Tables built with `new` or `with_format` record
   none. While the tables exist they borrow the set, so it cannot be
   released or moved.
3. Both validators pass `tables.pinned_for()` to `collect`, which,
   after the group audit names the translating unit, refuses unless
   the pin names exactly this domain: the ledger claim's domain id,
   the lease owner's segment, bus, device and function, the audited
   unit's register base, and the validator's backend
   (`pinned_for_domain`).
4. The VT-d QEMU smoke's under-IR stage builds its tables with
   `DmaPageTables::pinned` and refuses to go on unless they are pinned
   for the domain it attaches. No new serial line: the smoke does not
   call the validator.

No register is read or written that was not already.

## Evidence

- Host tests: 295 pass (1 new; the VT-d and AMD-Vi validator tests
  now build their tables from pinned sets). Identical tables at the
  same frames mint only when pinned for this domain; a pin for another
  id, function, unit or backend refuses, as do unpinned tables; with
  the group's unit moved to another base, only a pin naming that base
  mints.
- Mutations: 17 of 17 caught (each field of the pin check, the family
  mapping both ways, the constructor recording the pin, the unpinned
  default, `page_addresses`).
- `make test` passes. Kernel warnings unchanged from ADR-0170
  (354/288/290/288/326).
- QEMU: CI only (no local QEMU here). The smoke change is a
  precondition check on the existing stage; emulator evidence only,
  not physical hardware.

## Limits

- A pin proves the frames stay the tables' until release; it does not
  prove the caller will ever release them (a dropped set leaks, by
  design).
- The first VT-d smoke stage and the AMD-Vi smoke still build tables
  without a pinned set; they do not call the validator.
- Root, context and AMD device-table pages are not pinned per domain.
- Production DMA stays denied: AMD-Vi has no interrupt-remapping
  producer and nothing calls the validator outside host tests.
