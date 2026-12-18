# ADR-0230: Overlapping private Ring 3 ELF execution on two APs

## Context

The original AP Ring 3 fixtures execute one fixed ELF payload with its private
CR3, GDT, TSS and DPL3 INT80 entry. The separate SMP kernel scheduler moves
saved CPL0 contexts across APs. General user scheduling additionally needs
evidence that two distinct user address spaces can be active on different
APs without aliasing mappings or overwriting the other AP's selector and
stack ownership.

## Decision

Add an independent `ap-ring3-dual-elf-smoke` feature while retaining the
existing single-AP flavors. The BSP stages fourteen distinct PMM frames:
two sets of three lower-level page tables, RX text, RW/NX data, RW/NX user
stack and private root. Both test ELFs use the same virtual addresses and
different write sentinels. The existing ELF preflight, page materialization,
and kernel-half graft/audit contracts check the images before publication.

Each selected AP gets its own per-index selector and TSS.RSP0 expectations,
its own canary-protected RSP0 stack, and a DPL3 INT80 gate. The two APs
verify local identity, physical CR3 and real privilege-transition frames
at both traps. The first trap barrier verifies that both private roots
are still active and reads both distinct data bytes before either guest
can proceed to its second CPL3 write. The second trap records the new
sentinel and completes the process.

One AP deliberately holds its private root at the terminal INT80. The BSP
uses the same retirement predicate used for the final reap and requires
refusal while the peer is still live, with all fourteen frames allocated.
Only after release and both actual MOV CR3 departures does BSP audit all
private page tables, the supervisor-only high half, all frame identities
and both final bytes. Revoke entry, scrub/read back each page, release all
fourteen frames, and verify PMM restoration and double-free refusal.

This fixture uses trusted position-independent test code, IF=0, no PCID,
fixed AP placement, and statically pinned supervisor stacks with canaries.
The two private roots have no other borrowers and are never re-entered.
The normal kernel and historical AP fixtures retain their own behaviors.
General dynamic creation/exit, IRQ-driven multicore user scheduling,
user process migration, guarded dynamic kernel-stack reclamation,
cross-CPU TLB shootdown and physical-machine acceptance remain separate.

## Acceptance

- Independent QEMU boots with 3 and 4 vCPUs.
- Both native ELF guests produce two genuine CPL3-origin INT80 traps and
  one IRETQ return each. Both first traps overlap in distinct active roots
  before either guest can exit.
- Deliberately held live root prevents the final retirement predicate from
  authorizing reclamation. Exact 14-frame cleanup follows real CR3 departure
  of both APs.
- Host validator checks exact ordered serial evidence, unique processor and
  physical frame identities, distinct RSP0 stacks and sentinels, boot-root
  exclusion, negative held-root evidence, and QEMU's success exit code.
- Preserve all six pre-existing AP Ring 3 hardware/reclaim/borrower gates.
- Mandatory P0 CI step `make ap-ring3-dual-elf-smoke` plus validator unit tests
  in `make test`.
