# ADR-0229: Bind SMP transitions to the exact dispatch

## Context

The fixed-slot SMP scheduler already transfers preempted kernel contexts
between APs and supports parking and waking a task. Its former return
interface accepted a CPU and task index alone. After a task was dispatched
again on the same CPU, an earlier completion with those two values could
release the new dispatch. Queue tokens also named only the task index.

General user-process scheduling needs explicit ownership of each dispatch
and a way to retire a blocked wait without making it runnable first.

## Decision

- Keep the existing atomic task state word and per-CPU deques. Encode the
  completed-slice count in the high half of each nonzero queue token.
- Bind preemption, block and retirement to the opaque dispatch identity
  returned by `pick`: task index, owning CPU and completed-slice count.
  Compare the entire expected running word before changing state.
- Return an opaque wait ticket when a dispatch blocks. Waking and cancelling
  compete on the same blocked state with a compare-and-swap. Cancellation
  records Done without publishing a queue entry or accounting another IRQ.
- Preserve the existing no-wrap slice check, acquire/release publication,
  deque owner contract, and no-allocation capacity bound.
- Keep the actual context and memory retirement protocol outside the policy.
  Ticket holders must authenticate events and use the same scheduler bank.
  Slots are still single-admission; reusable generations, process creation,
  user CR3/TSS/XSAVE migration and physical-machine evidence remain separate.

## Verification

Host tests cover stale claims after same-CPU re-dispatch, stale queue tokens
after requeue, stale wait tickets, a 128-iteration competing wake/cancel
test and publication failure. The existing multi-threaded work-stealing
tests still exercise 24 tasks across four threads.

The AP scheduler QEMU gate retains all six tasks and 36 real timer
interrupts. For every resumed slice, it now attempts the prior dispatch's
preempt, block and retire operations and requires all three to be refused
while the new dispatch stays Running. The validator requires exactly
30 such sets of refusals in each 3-, 4- and 5-vCPU run. The parked-task
snapshot carries the actual wait ticket; late duplicate wake and cancel
are refused after it is released. The original saved-frame, XMM, migration,
canary, IRQ, queue and progress evidence remains mandatory.

Cancellation of a blocked wait is verified at policy/host level; this
change does not free a live stack or claim real Ring 3 cancellation.
