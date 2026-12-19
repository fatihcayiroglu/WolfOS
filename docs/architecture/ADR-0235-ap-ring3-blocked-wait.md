# ADR-0235: Exact blocked user wait across peer timer progress

## Context

ADR-0234 exercised repeated real timer-driven dispatch, with both tasks
always runnable between interrupts. A user process must also be able
to stop running while its resources remain pinned, and re-enter only
after an authenticated event matches its specific blocked wait.

## Decision

Add a separate `ap-ring3-blocking-scheduler-smoke` flavor reusing the
independently linked legacy FX/progress ELFs and real scheduler
generation contract. The initial INT80 of guest 0 denotes a trusted
blocking syscall; guest 1's initial INT80 arms its worker timer. Both
first traps overlap in their disjoint roots. Guest 0 validates all
integer and legacy FX state, prepares its local timer masked/stopped,
saves by value, departs its CR3 and clears ACTIVE before publishing
`Sched::block`. Keep the ticket on its AP's pinned kernel stack. A
duplicate running claim is denied. No user instruction executes on the
blocked root until wake.

Guest 1 runs three genuine xAPIC one-shot quanta, with fresh private
user progress each time, exact ISR/EOI checks and two same-AP resumed
slices. Before each arm, the idle AP checks its boot CR3, exact blocked
state, unchanged blocked progress/release bytes and that the actual
scheduler returns no runnable task while the worker runs. Each worker
IRQ saves and departs its CR3 before queue publication. BSP observes
both inactive, one blocked, one queued, no retireable root and all 14
frames pinned, then releases that epoch. No stale dispatch can requeue
the task or interfere with a later running generation.

Only the third BSP-attested peer IRQ completion authorizes the waiting
AP to call `wake_blocked` with its original ticket. Check duplicate
wake and cancellation refusal before allowing peer claim. Both APs
steal the opposite queue's exact token, consume and clear the saved
architectural state on their own local stacks, and install the peer's
root. Release the private terminal byte; the formerly blocked process
must actually execute its user progress instruction after wake. Both
real terminal INT80s verify full integer and legacy FX registers and
restore local kernel FX baselines. Retire exact claims only after CR3
departure; require empty queues, held-live refusal and exact
14-frame scrub/free, allocator balance and duplicate-free refusal.

## Acceptance

- One actual blocking INT80, three actual peer timer IRQs and EOIs,
  three successful empty idle checks, three blocked/queued epochs
  that deny retirement, and exactly one wake after the third epoch.
- Two local worker resumes and two cross-AP final migrations; four
  consumed/scrubbed transfer slots, six stale claim refusals, two
  stale wait-operation refusals. Distinct roots, stacks and legacy
  FX signatures verified independently by the host.
- Separate P0 gate at 3 and 4 vCPUs; local QEMU 8.2.2 and 10.0.13.
  Retain the preceding independent dual, voluntary, timer, FX and
  repeated scheduler gates.

## Limits

The event is the fixture's BSP-attested third peer timer completion,
not a general IPC/device/timer wait API. The waiting AP spins in its
trusted interrupt handler, rather than entering a production idle loop
or switching arbitrary kernel stacks. The two ELFs and their placement
policy are fixed, with no task pool reuse, cancellation of a live user
process, asynchronous user fault handling, general syscall ABI or
extended XSAVE/TLS context. This is an ownership and liveness proof for
a bounded QEMU schedule, not production scheduling or physical hardware
validation.
