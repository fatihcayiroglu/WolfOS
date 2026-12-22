# ADR-0346: Process priorities by weighted round robin

## Context

The desktop ran its processes in plain round robin (ADR-0341): every
ready process got one slice per round, whatever it was doing. There was
no way to give an interactive program more of the CPU than a background
job, or to push a busy loop down.

## Decision

- Each process has a priority, low, normal (the default) or high, with a
  weight of 1, 2 or 4. `run_queue::RoundRobin` goes round the process
  slots in order and lets each ready process run that many slices in a
  row before the next one's turn. A process that sleeps, waits for the
  desktop or ends gives up the rest of its turn.
- Every ready process runs at least once per round, so none starves; the
  shares follow the weights (with one of each ready, 1:2:4).
- `nice PID low|normal|high` sets it from WolfShell; `ps` shows it. The
  kernel logs `WOLFOS_APP_PRIORITY pid= priority=`.

## Assertion change

`ps` gained a PRIORITY column, so the shell test that matches its whole
table now expects `normal` at the end of each row. No other expectation
changed.

## Evidence

Host tests of the scheduler policy (turn lengths, the 10:20:40 share of
70 slices, giving up a turn) and of `nice` and `ps`. The desktop QEMU
smoke raises the running `spin` to high with `nice 3 high` and goes on to
kill it. Emulator evidence only; the share of CPU on QEMU is not measured
by the smoke.

## Consequences

Still one CPU: placing processes on other CPUs stays future work.
