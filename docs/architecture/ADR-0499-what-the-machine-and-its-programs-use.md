# ADR-0499: What the machine and its programs use

Status: accepted.

## Context

WolfOS told how fast the processors run, how warm they are and how full the
battery is, but not how much power goes where. The plan asks for the energy of
each program, and for a look at the limit of sixteen processors.

## Decision

- **Measured or not told.** The energy of the processors comes from the counter
  they have for it: Intel's from Sandy Bridge on, but not its small ones with
  another unit, and AMD's from family 17h on where CPUID names it. A machine
  without one, and a virtual machine, whose host has it, says so. The power of
  the whole machine is what its battery says it gives.
- **A program's part is an estimate** and is called one ("about"). What the
  processors use above the least they were seen to need is shared by the time
  each program ran. What the kernel and the desktop do stays with nobody.
- **Shown** by `energy`: the machine, the processors, and the eight programs that
  ran longest, with their time and, where it is measured, their joules; and the
  processors' watts on WolfMonitor's page of sensors.
- **Once a second** with the rest of WolfPower, so a machine that does nothing is
  not woken for it. The counter is only read, on the first processor.

## The limit of sixteen processors, looked at again

- `ap_desktop::MAX_APS` is 15. The boot goes through up to 256 processors and
  leaves the others parked in `hlt`, so a larger machine works, with 16 of them.
- What stands in the way of more: programs, of which eight run at once
  (`user_app::MAX`), so that more processors would find nothing to do; the local
  APIC, which is used by its page alone, so that only 8-bit identifiers can be
  reached and a machine whose firmware turned x2APIC on keeps all but the first
  processor parked; and WolfMonitor's page of sixteen.
- The masks of processors have 64 bits, and mailboxes, stacks and TLB rounds are
  sized by the one constant. The order is therefore: more programs at once
  first, then x2APIC, then the constant. Raising it now would only cost memory.
- 1, 2, 4, 8 and 16 processors are tested as before (`make desktop-smp-smoke`,
  `make desktop-sleep-smoke`, `make desktop-hibernate-smoke`).

## Evidence

- Unit tests: both makers' counters with their unit and their wrap, machines
  without one, how energy is shared, programs that end or are too many, and
  what `energy` says with and without a meter.
- `make desktop-sensors-smoke`: the normal ISO in QEMU finds no meter and says so,
  while the table's battery gives its 10 W.

## Limits

**No real counter was read**: QEMU has none. The package's counter knows nothing
of the screen, disks or a graphics card of its own.
