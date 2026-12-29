# ADR-0488: How fast the processors run and how deep they sleep

## Context

The policy of ADR-0487 says how much of their speed the processors may use.
Nothing told them. They ran as the firmware had left them, idle ones slept only
as deep as `hlt` lets them, and nobody could see how fast they really were.

## Decision

- **CPUID decides, not a list of products** (`model/src/cpu_speed.rs`). Used
  are Intel's HWP and AMD's CPPC, where the processor chooses its speed within
  limits it is given; and where there is neither, Intel's SpeedStep from
  Nehalem to Broadwell and AMD's P-states of families 17h, 19h and 1Ah, where
  the kernel follows each processor's work once a second.
- **Only what the processor names.** A limit lies between the lowest and the
  highest speed its own registers tell of; a range that makes no sense is
  none. Voltages, turbo and temperature limits are never written.
- **Profiles.** The ceiling is the policy's, heat included; the preference
  between speed and energy (EPP, or the older energy bias) is the profile's.
- **In a virtual machine nothing is touched**: the host decides, and WolfOS says
  so. Neither on a make or family it doesn't know.
- **A register that isn't there does not end the kernel** (`kernel/src/msr.rs`).
  Speed registers are read and written by two instructions whose #GP is
  answered with "no"; any other #GP ends the kernel as before. After a refusal
  that processor's speed is left alone.
- **Each processor sets its own.** An AP finds its wish in an atomic before it
  runs a program or sleeps; a sleeping one is not woken for it (ADR-0461 stays
  as it is).
- **Deep sleep.** On an Intel processor whose clock goes on in deep sleep, idle
  ones wait in MWAIT: down to C3's hint when balanced, to the deepest when
  saving, and in `hlt` for performance, as everywhere else.
- **The speed shown is counted**: APERF against MPERF, between two seconds.
  Without these counters none is shown. `power` and WolfMonitor's power page
  tell of it.

## Evidence

Host tests with registers in software: limits and preferences to the bit, each
missing or refusing register, ranges without sense, a virtual machine where any
access fails the test. `make exception-smoke`: in QEMU a register is read, a
value is taken, and one that QEMU refuses with #GP is reported and survived.
`make desktop-smp-smoke` with 1, 2, 4, 8 and 16 processors: idle APs still take
0.0% of a host processor and the first at most 1%, as before.

## Limits

**No speed register was ever written on a physical processor.** QEMU has none
of them, and says it is a virtual machine. The deep sleep was not run either.
AMD's deeper idle states need the ports of the firmware's `_CST`, and SpeedStep
of laptops the firmware's `_PPC` limits: neither is read. The first processor
still wakes 100 times a second.
