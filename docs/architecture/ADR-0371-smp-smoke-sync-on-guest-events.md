# ADR-0371: The desktop SMP smoke waits on guest events, not on wall time

## Context

Main's P0 for `a14d211` failed in `make desktop-smp-smoke` at 16 CPUs:
`taskset` for the first `simd` never answered, because that `simd` had
already exited. The script waited a fixed two seconds before moving it.
With 16 CPUs each `simd` has an AP to itself, and on a fast runner it
finishes its 96 rounds in about that time. Moving it without any wait
fails the other way: it has not yet run on its AP (`ran=0x1`).

Running the smoke repeatedly also showed a second race. When a pinned spin
is called back by IPI, the AP can end the slice by its timer just before
the IPI arrives. The slice is then back on that AP, and the spin moves
safely, but no `WOLFOS_APP_RECALLED` line is written, so the check failed
(1 run in 5 at 8 CPUs).

## Decision

- The kernel writes `WOLFOS_APP_ON_AP pid=N cpu=C` once per process, when
  the first slice of it comes back from an AP. The smoke waits for that
  line before it moves the first `simd`. The `simd` is then known to have
  run on an AP and still has most of its rounds left.
- When a recall IPI crosses a slice that ended another way first, the
  kernel writes `WOLFOS_APP_RECALL_CROSSED pid=N cpu=C by=timer|call|fault|refused`.
- The smoke accepts either line as the slice being back on the AP it was
  called from. Both are required between the recall and the move or the
  exit, on that same AP. Only `WOLFOS_APP_RECALLED` counts as a call back
  by IPI in its summary, and at least one kill must still be called back
  that way.
- The session smoke's recall check is unchanged: it still requires the
  kill to be taken by IPI.

## Consequences

- The move no longer depends on runner speed.
- Two new host tests cover a crossed recall: one on the right AP passes,
  one on another AP fails. A crossed kill recall is not counted as a call
  back by IPI.
