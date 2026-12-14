# ADR-0123: VT-d interrupt-remapping enable and shutdown, owner-bound

## Status

Accepted for the QEMU acceptance path only. Adds the first producer
that writes VT-d interrupt-remapping registers
(`kernel/src/vtd_ir_runtime.rs`). It has no production caller: the
kernel does not yet convert I/O APIC or MSI sources to remappable
format, and real hardware with IRE set and CFIS clear blocks
compatibility-format interrupts. Production DMA stays denied.

## Context

ADR-0122 verified the VT-d IR encodings against QEMU v8.2.2 (the CI
device) and master. Bedo's P1 direction asks for the full IR path:
capability checks, allocation, IRTA, SIRTP/IRTPS, IRE with IRES
readback, IEC invalidation, shutdown and rollback, sealed evidence,
QEMU acceptance and negative tests, with no speculative register
writes. Every register this producer touches is one ADR-0116 or
ADR-0122 verified: GCMD 0x18, GSTS 0x1C, ECAP 0x10, FSTS 0x34,
IQH 0x80, IQT 0x88, IQA 0x90, IRTA 0xB8.

## Decision

`enable_vtd_interrupt_remapping(owner, platform, unit, max_polls)`
takes the exclusive `VtdUnitOwner` from ADR-0119 by `&mut`, so the
single-owner guarantee is the type system's and the ownership
ledger's, not an assumption.

Refusals before any register access: zero poll budget; table,
queue or status frames that are unaligned, outside the address
width or share a page; an owner or accessor not bound to the
declared unit; IR already started by this owner; generation
counter exhausted.

Refusals before any write: ECAP all-ones (unresponsive) or missing
QI or IR; GSTS showing QIES or IRES (`UnitAlreadyEnabled`) or any
bit other than a latched RTPS (`DeviceMismatch`). Requiring IRTPS
clear means the SIRTP transition is observed, not inherited.

Memory preparation: all 256 IRTEs written not-present and read
back; the 256-slot queue zeroed; IQH must read 0. Only then is the
owner marked IR-live and a new IR generation minted.

Register sequence (each GCMD write keeps the level bits from GSTS
and adds one change, never echoing RTPS or IRTPS, because QEMU
computes `changed = status ^ val`):

1. IQT = 0, IQA = queue | QS 0 (256 slots), GCMD QIE; QIES must hold
   on two reads with TES, IRES and IRTPS refused inside the poll;
   IQA must read back (QEMU reports it only once QIE latched it).
2. IRTA = table | S 7 (256 entries), xAPIC format; readback; GSTS
   must equal start | QIES.
3. GCMD SIRTP (one-shot); IRTPS must hold on two reads with TES and
   IRES refused; QIES must still be set.
4. Global IEC plus a status-write wait through the queue: status
   word cleared and read back, every descriptor read back, IQT
   advanced, then completion requires FSTS.IQE clear, the status
   word equal to the cookie and IQH equal to the new tail. GSTS must
   then equal start | QIES | IRTPS.
5. GCMD IRE; IRES must hold on two reads with TES refused; final
   GSTS must equal start | QIES | IRTPS | IRES exactly.

The result is `VtdIrEnabled`, a token with private fields bound to
register base, segment, owner epoch and IR generation, carrying the
IRTA and IQA values. `recheck_vtd_ir_enabled` refuses a token from
another epoch or generation before any register access, then needs
QIES, IRTPS and IRES and equal IRTA and IQA readbacks.

`disable_vtd_interrupt_remapping` advances the IR generation first
(every token dies before the first shutdown write), clears IRE and
waits for IRES clear on two reads, then, if QIES is set, queues a
wait so the last processed descriptor is a wait (QEMU's condition
for honouring QIE off), clears QIE and waits for QIES clear. Only
when IRES and QIES then read clear on two further reads is the owner
marked not IR-live, which is what lets the table, queue and status
frames be released. It is also the rollback for every failed enable
step; the original error is returned either way.

`VtdUnitOwner` drops with the ownership ledger poisoned while either
the root table or interrupt remapping may be live, so a lost owner
cannot be re-claimed into a unit whose frames may still be in use.

## QEMU facts this depends on (v8.2.2 and master)

- IRTPS is set by SIRTP and never cleared, not even by IRE off. A
  second enable in the same boot therefore refuses with
  `DeviceMismatch` and no write. That is by design: the transition
  cannot be observed again.
- QIE off is ignored unless head == tail and the last descriptor
  was a wait. Shutdown makes that true before clearing QIE.
- QEMU does not model CFI blocking; compatibility-format MSIs still
  arrive with IRE on. Real hardware blocks them when CFIS is clear,
  which is why no production caller exists yet.
- The flush after every IRTE, descriptor and status write is
  unconditional (`clflush` + `mfence` in the smoke platform); QEMU
  defines no ECAP coherency bit, so none is relied on.

## Evidence

- Host tests against a fake unit that follows QEMU's `intel_iommu.c`
  for GCMD, QIE latching, synchronous queue processing, wait status
  writes, the QIE-disable condition and IRTPS latching: 159 tests
  pass, 30 repeated runs with no failure. Injections cover SIRTP or
  IRE ignored, IRTA or IQA not reading back, queue error, wait status
  never written, IQH stuck, descriptor not reading back, stale
  head or tail, extra GSTS bits at each step, an IRES glitch, a
  latched IQE before shutdown and QIE that will not turn off.
- Mutation check: 34 hand-written mutants of the producer, all
  killed. One clause in the token check (`!ir_may_be_live`) was
  equivalent, because every path that clears that flag advances the
  generation first; it was removed.
- QEMU acceptance (`-device intel-iommu,intremap=on`): the smoke
  enables IR after the root-table shutdown, refuses a re-enable,
  disables, and checks a stale token and the latched re-enable. The
  four `WOLFOS_QEMU_IOMMU_IR_*` serial lines are required, once
  each and in order, by `scripts/qemu_iommu_smoke.py`.

## Not done

- No IRTE is ever made present, and no interrupt is remapped yet.
  The next step is an EDU MSI routed through one present IRTE, with
  negatives for a not-present entry and a source-id mismatch.
- `GateCounts.int_remap_*` in the DMA validators is not yet replaced
  by this token.
- AMD-Vi interrupt remapping: no verified AMD source yet.
- Physical hardware: not run. This is host and emulator evidence
  only.
