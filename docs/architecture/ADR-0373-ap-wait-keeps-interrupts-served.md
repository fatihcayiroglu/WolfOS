# ADR-0373: The AP wait keeps the clock and the keyboard served

## Context

With 8 or 16 vCPUs busy, the desktop SMP smoke sometimes ran a typed line
wrong: `taskset` ran, but no affinity changed. ADR-0371's addendum typed
the line up to four times. That hid the fault instead of finding it.

A debug build logged every line the shell took in and the IRQ1 count at
poweroff:

- The line `taskset 6 0x1` arrived as `taskset x1`. In another run it
  arrived as `taskset  0x1`. The shell, its 128-byte line and the
  desktop's 256-byte scan code queue never overflowed or dropped a byte.
- IRQ1 fired exactly once for each byte that reached the guest. That was
  344 in a clean run, 6 fewer than typed in the bad one. The 3 keys were
  lost before the guest saw them, in QEMU's PS/2 controller. That
  controller holds 16 bytes (`PS2_QUEUE_SIZE`, QEMU 8.2.2) and drops the
  rest without a word while the guest does not read port 0x60.
- `run_aps` runs with interrupts off and waits for AP handovers in
  `settle`, for up to 200 000 spins in each pass. The comment said that was
  "well under a clock tick". Under TCG each `pause` costs about 5 µs: one
  pass measured 0.28 s, and others up to 0.7 s, with IRQ1 held off
  (rdtsc on a 2.1 GHz host). The PIT clock lost about three ticks in four
  for the same reason.
- 8 keys arrive in about 0.8 s at QEMU's 100 ms hold. Such passes, close
  together, let the 16-byte queue fill.
- There was a second, harmless effect. While keys kept coming, the main
  loop always found a byte waiting, so it never reached its idle branch.
  The background programs then waited until typing stopped, as the logs
  showed (`ON_AP` only after the last key).

## Decision

- `settle` opens interrupts for one instruction every 1024 spins
  (`INTERRUPT_WINDOW`). This is sound for the table: only the BSP's
  clock, keyboard and mouse handlers can run then. None of them touches
  the table, because the clock's CPL3 branch needs `RUNNING`, which is
  false outside `step`. The spin budget, the handover protocol and the
  order of the APs' slices are unchanged.
- The SMP smoke counts every keyboard byte it sends: a make and a break
  code per key, four bytes for a Shift chord. `check_keys` then requires
  the poweroff count line to show exactly that many IRQ1s, each
  acknowledged, none dropped and none lost.
  - The last Enter goes down alone, after the held releases have drained.
    Its break code is therefore never sent, and the count is exact.
  - A key lost anywhere, even a break code that would leave the typed
    line looking right, now fails the run and names the shortfall.
- The `taskset` retry from ADR-0371's addendum is removed: the line is
  typed once.

## Evidence

- Debug build, 16 CPUs:
  - before the change, two of six runs lost keys;
  - with the window, four of four runs got all 344 bytes and every line
    right.
- Final build, `make desktop-smp-smoke` (emulator validation, QEMU 8.2.2
  TCG on a 4-core host): every run passed, and every byte typed arrived.

  | Run | Bytes typed |
  |---|---|
  | 1 CPU | 131 |
  | 2 CPUs | 163 |
  | 4 CPUs | 267 |
  | 8 CPUs | 343 |
  | 16 CPUs | 343 |
  | 2 CPUs, qemu64 with fxsr | 163 |
  | 4 CPUs, AP stall | 193 |

  This is emulator evidence only: no physical hardware was run.

## Consequences

- With 15 APs busy, the longest time IRQ1 can wait during the AP wait
  falls from up to 200 000 spins to 1024. That is about 5 ms under TCG,
  and microseconds on hardware.
- The parts of `run_aps` outside the wait still run with interrupts off.
  They measured under 0.1 s in the worst pass seen.
