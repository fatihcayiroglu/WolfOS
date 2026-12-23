# ADR-0364: Balancing desktop programs by measured load

## Context

The balancer of ADR-0361 moved a program when one CPU held two more
processes than another, counting processes whatever they were doing. A
sleeping program counted as load, a CPU running one busy program and
one waiting program looked balanced, and nothing kept a program from
moving back and forth.

## Decision

- **What it measures.** Each pass `user_app::balance` counts, per CPU,
  the programs that are ready or running there (its queue) and adds up
  the ticks ready programs waited beyond the one the CPU runs. Every
  window of 25 ticks it turns them into each CPU's busy share (from
  `ap_desktop::usage`, the busy ticks the BSP's clock samples) and its
  waiting share, in percent.
- **Three rules, in order** (`smp_balance::plan`, host-tested):
  1. the BSP has a queue and an AP has none: move from the BSP to it,
     since the BSP also runs the desktop;
  2. two APs' queues differ by two or more: move from the longer to the
     shorter (ties go to the less busy);
  3. an AP has two or more queued and its programs waited at least half
     the window (`CROWDED`) while the BSP has none: move one to the BSP,
     so no program starves behind another.
- **Fewer moves.** At most one move per window; a program moves only if
  it has run at least one slice, its affinity allows the target, and it
  has not moved in the last 50 ticks. A program between slices moves at
  once; a running one is called back (ADR-0362) and moves on a later
  pass.
- **The desktop stays responsive.** Rule 1 keeps programs off the BSP
  whenever an AP is idle, and the BSP's own work is never queued.

## Evidence

Host tests for each rule and a walk that never cycles; in QEMU the SMP
smoke shows spins spread over distinct APs, a spin crowded by simd moved
to the BSP and back once an AP was free, and both simd runs finishing.

## Consequences

Busy shares come from whole ticks, so they are coarse for short windows.
