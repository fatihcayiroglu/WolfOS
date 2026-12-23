# ADR-0368: Process-context identifiers for desktop programs

## Context

Every CR3 load dropped every non-global translation, so each program
refilled its TLB at the start of every slice, and its translations were
gone by the time it ran again.

## Decision

- **Only what CPUID reports.** PCID (leaf 1 ECX bit 17) and INVPCID
  (leaf 7 EBX bit 10); CR4.PCIDE is set on the BSP before the clock
  starts, only if CR3's identifier bits are zero then, and on each AP
  only if it reports the same; an AP that cannot follow does not run
  programs. Without PCID nothing changes. Bit positions from Linux v6.12
  `cpufeatures.h`, `processor-flags.h` and `invpcid.h` (project refs).
- **Identifiers.** Each live program takes one of 1 to 4095 (next fit);
  0 stays the boot root's. With none free a program runs without one.
  An identifier is free again only once its program's slot is.
- **When translations are kept.** A program's `Tlb.fresh_on` has a bit
  per CPU. A slice on a CPU whose bit is set loads CR3 with the no-flush
  bit; otherwise without it, which drops that identifier's translations
  there, and sets the bit. Every memory call clears it for every program
  (page tables changed, the caller's or a grantee's, and none runs then);
  a change in the kernel's live mapper count (`paging::live_maps`) clears
  it; a new program starts with none, so a reused identifier is dropped
  on every CPU before it is used. The boot root is always loaded without
  the no-flush bit.
- **TLB rounds keep their guarantee.** A CPU acknowledging a retirement
  round (ADR-0361) first drops every identifier's translations: INVPCID
  all contexts (type 3), else a CR4.PGE toggle, else (no PCID) a CR3
  reload as before.

## Evidence

Host tests: CPUID decoding, the identifier pool (unique while live,
reused only after release), when a slice keeps or drops translations,
and a reused identifier starting cold. QEMU TCG reports no PCID (even
with `-cpu max,+pcid`) and there is no KVM here, so in QEMU only the
fallback path ran: the SMP smoke checks that the TLB mode is `flush`
and nothing was counted. The PCID path has not run on any CPU, emulated
or physical.

## Consequences

The first machine with PCID to run it is its first real test.
