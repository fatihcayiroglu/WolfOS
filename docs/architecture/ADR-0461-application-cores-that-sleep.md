# ADR-0461: Application cores that sleep when they have nothing to do

## Context

An application processor (AP) of the desktop waited for its next order in a
loop (ADR-0360). With the desktop idle, each one kept a host CPU, or a real
core, fully busy. The first processor already slept between interrupts.

## Decision

- **Sleep and ring.** An AP without an order halts. The BSP wakes it with a
  fixed IPI (vector 0xE9) when it puts an order or a TLB round in its
  mailbox, and only if the AP says it sleeps.
- **No lost wakeup.** The AP, interrupts off, first says it sleeps, then
  looks at its mailbox, then runs `sti; hlt` as one step. The BSP first
  writes the mailbox, then looks whether the AP sleeps. All four accesses
  are SeqCst, so one side always sees the other, and an IPI that comes
  before the `hlt` stays pending until it and ends it at once
  (`kernel/src/core_rest.rs`).
- **A moment awake first.** After a slice or a flush an AP looks 2000 more
  times before it sleeps, so a program's system calls in a row need no IPI
  each.
- **Interrupts in the kernel.** An AP now takes interrupts at CPL0, but only
  in that halt. A timer interrupt or recall that outlived its slice is
  acknowledged and dropped there; before, it stopped the core or ended the
  next slice early. A ring that lands in a program returns to it.
- **The watchdog asks.** A sleeping AP has no heartbeat (this amends
  ADR-0367). One that runs no program and was quiet for 100 ticks is rung,
  and a live one counts a beat. It is given up only 300 ticks after it was
  first asked, so time the BSP spent elsewhere never counts against it.
  For a running slice nothing changes.
- **An AP out of use keeps nobody awake.** The BSP no longer counts the slice
  or TLB round such an AP holds as work to wait for; it spun from then on.
- **What does not change.** The usage counts come from the BSP's clock and a
  flag that is set only while a program runs, so sleep never counts as use.
  Poweroff, reboot and halt ask nothing of an AP but the TLB rounds of the
  programs they end, and those ring it.

## Evidence

QEMU 8.2.2 (TCG, four host CPUs), normal ISO, host CPU time of each virtual
CPU's thread over four seconds with nothing running:

| CPUs | APs before, each | APs now, each | first CPU now |
|---|---|---|---|
| 2 | 98.5% | 0.0% | 0.7% |
| 4 | 85 to 87% | 0.0% | 0.5% |
| 16 | 25 to 28% | 0.0% | 0.5% |

(With 4 and 16 the APs shared the host's four CPUs.) From the log line that
a program was started to the line that it ran on an AP, median of 15 starts
of `hello`: 5.9 ms before and 5.8 ms now with 2 CPUs, 5.2 and 4.0 ms with 4,
17.0 and 4.5 ms with 16.

`scripts/qemu_desktop_smp_smoke.py` measures the idle share twice in each
run, before the first program and after the last, and fails above 5% for an
AP or 25% for the first CPU; it fails on the kernel before this change. It
also checks that the processor report counts APs with a program as busy and
the others as free. Host tests run the handshake between two threads for
200 000 orders, where one lost wakeup stops the run, and the watchdog's
decisions. Emulator evidence only: no physical machine and no power use was
measured.

## Consequences

An idle AP is woken about every other second for the watchdog. `hlt` is the
only sleep: deeper states (MWAIT, ACPI C-states) are not used. While any
program is ready or runs on an AP, the BSP still loops to serve it.
