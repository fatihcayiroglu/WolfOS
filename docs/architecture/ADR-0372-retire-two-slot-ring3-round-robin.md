# ADR-0372: Retire the two-slot Ring3 round-robin policy

## Context

`kernel/src/ring3_round_robin.rs` (#98, #99, 2026-10-16) was a two-slot
timer round-robin policy for the first real xAPIC preemption proof. The
same day, #122 moved the hardware timer and system-call handoffs to
`ring3_runqueue` (ADR-0044). That queue has N slots, generation-safe
handles, READY, RUNNING, BLOCKED and EXITED states, event-bound waits,
quanta, and it keeps cooperative yields apart from timer switches.

Since #122, nothing calls `ring3_round_robin`. It is still compiled into
`p2-ring3-timer-preempt-smoke` and the stages that imply it, where every
item of it is unused (ADR-0370). Its host tests still ran in `make test`.

## Decision

- Remove `ring3_round_robin.rs`, its module declaration and its `make test`
  lines.
- Keep its scenarios: four new host tests run them on
  `Ring3RunQueue<2>`:
  - eight timer rotations without a yield;
  - wrong owner, duplicate PID and full ledger, each leaving the queue
    unchanged;
  - a lone runnable PID kept until a peer arrives;
  - timer ticks and yields kept apart.
- Its overflow test is already covered by
  `every_error_preserves_entire_state_even_on_u64_overflow`.

## Consequences

The scheduling behaviour that the hardware path uses does not change. The
one difference from the old policy is deliberate and older than this
change: `ring3_runqueue` never counts a voluntary yield as a timer switch.
The ported test asserts exactly that (2 timer switches, not 10).
