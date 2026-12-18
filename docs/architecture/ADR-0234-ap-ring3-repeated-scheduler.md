# ADR-0234: Repeated hardware-preempted user dispatch using SMP queues

## Context

ADR-0233 validates one real timer-driven cross-AP transfer of integer
and legacy floating-point state per independently linked private CPL3
ELF. The ordinary SMP scheduler already implements one-use generation
tokens; the user fixture should exercise those transitions rather than
only a one-shot handoff.

## Decision

Add the isolated `ap-ring3-repeated-scheduler-smoke` feature. The two
selected APs each admit and pick one guest using the real bounded
`Sched` and `StealDeque` implementation. For five rounds, each arms
a local xAPIC one-shot, validates fresh guest work (a private volatile
progress byte set by actual CPL3 instructions), takes and acknowledges
the genuine interrupt, and saves the complete checked integer and FX
frames in the process-owned banks. Both guests overlap before either
leaves. Each AP returns to boot CR3 and releases the active bit before
publishing a new exact-generation scheduler token with `preempted`.

At each epoch the BSP observes both queued tasks, exactly one token per
queue, no active or done guests, all 14 leased pages still allocated,
and retirement refusal. Only then release the peers. A new
`Sched::steal_from` API selects the other queue without touching the
caller's own queue. It uses the same claim/state and generation checks
as local-first `pick`; the caller remains responsible for CPU identity
and placement. Reject duplicate old claims while queued and on later
same-CPU dispatches. On consuming the exclusive remote claim, the AP
checks the incoming process's saved frame and legacy FX signature,
copies them to its own local interrupt stack and clears/read-checks
both consumed process slots. Install the new CR3, restore state using
the existing assembly return path, and rearm the local timer for the
next quantum. RF is cleared as in ADR-0232. No source kernel stack
pointer crosses CPUs.

After round five each destination releases the guest's terminal branch
without a sixth timer. Actual terminal INT80 validates the full
integer and legacy FX state; restore the local kernel FX baseline,
depart the private CR3 and retire the exact current claim. Preserve
the held-live-root retirement refusal, independent mapping check and
exact 14-frame scrub/reap, allocator balance and duplicate-free
refusal of the previous fixture. The bounded schedule ends with both
tasks done and both queues empty.

## Acceptance

- 3 and 4 vCPUs, five actual one-shot interrupts per guest,
  ten EOIs and remote queue claims, no syscall-driven migrations.
- Five distinct quiescent but not retireable epochs, ten consumed
  and scrubbed slots, ten rejected queued stale claims and eight
  rejected running stale claims, two real terminal syscalls.
- Independently check ordered logs, process-to-root, source/destination
  LAPIC and RSP0 identities, exact legacy FX signatures, permitted
  RIP/flags, fresh work, claim and retirement evidence.
- Execute the separate previous dual, voluntary, timer and FX gates.
  QEMU 8.2.2 and 10.0.13 are local validation targets.

## Limits

This is an isolated, bounded two-guest, explicit alternating peer
policy, not general periodic scheduling, arbitrary process creation,
priority/fairness, load balancing, blocking syscalls, signals,
per-process TLS or physical hardware support. Only legacy x87/SSE
state is covered, not XSAVE/AVX. The BSP gate intentionally serializes
epochs to validate ownership; it is not a proposed production
synchronization policy. The broader user scheduler and extended
state remain future work.
