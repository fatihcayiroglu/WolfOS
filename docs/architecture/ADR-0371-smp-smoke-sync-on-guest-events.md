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

## Addendum: typing speed

Main's P0 for `04ade3d` failed the same 16-CPU step again. The new
`WOLFOS_APP_ON_AP` line came on time, but `simd` still exited before
`taskset` answered. QEMU's `send-key` holds each key for 100 ms by
default, so typing `taskset 6 0x1` and Enter takes about 1.4 seconds.
On a fast runner, `simd` with an AP to itself needs only about that long
for the rest of its run. The statement above that the move no longer
depends on runner speed was therefore wrong.

The first attempt typed that one command with 10 ms key holds. Main's P0
for `ebd881e` showed that this loses keys: the desktop logged
`WOLFOS_DESKTOP_COMMAND name=unknown`, and the move never happened.
Commands are typed with QEMU's default hold again.

Next, the moved `simd` ran four times its checks (`run simd 4 &`). That
failed too: on a 16-vCPU runner the desktop took more than four seconds
to take in the typed command while seven programs kept the other vCPUs
busy. Any fixed length races the desktop's speed.

So the moved `simd` now waits for its move. Run as `simd m`, it checks
its registers as before. At every fourth round it also asks for its CPU
mask (call 60) and, once that mask is the BSP alone, for the CPU it runs
on (call 62). It finishes only when the mask is the BSP alone and it runs
there, and after at least its usual 96 rounds. If no move comes within
3072 rounds, it exits 5 ("simd not moved"), which the smoke reports as a
failure, so a missing move cannot pass. It does not watch for the AP
itself: its first call after its first AP slice can come after the move.
The smoke's `WOLFOS_APP_ON_AP` wait and the kernel's CPU mask (`ran`)
show that it ran on an AP first. Without an argument, `simd` runs its 96
rounds as before.

On this change's P0 at 16 vCPUs, the desktop logged
`WOLFOS_DESKTOP_COMMAND name=taskset` but changed no affinity: the line
it took in was not the one typed. Since `simd m` waits for its move, the
smoke now types the move again when no affinity line follows within 30
seconds, at most four times. A wrong line that does change an affinity
logs a different `WOLFOS_APP_AFFINITY` line, and the check's exact list
of affinity lines fails on it. Why the busy desktop took in a different
line is not yet known.

The cause is now known, and the retry is gone. ADR-0373 found that keys
were lost in QEMU's PS/2 queue while `run_aps` kept IRQ1 off, and fixed
that in the kernel. The smoke now types the move once and checks that
every byte it typed arrived.
