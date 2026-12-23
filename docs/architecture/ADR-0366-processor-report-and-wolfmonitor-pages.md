# ADR-0366: The processor report and WolfMonitor's pages

## Context

WolfMonitor showed one line of CPU use. Nothing showed each processor's
state, queue and waiting, how often programs moved, the TLB rounds, how
the TLB and FPU state were kept, or where each program runs.

## Decision

- **One report.** `user_app::smp_report` builds `desktop_shell::SmpReport`:
  for each present CPU its state (boot, online, parked, fault), queue,
  busy and waiting share; moves, recalls, completed TLB rounds and their
  acknowledgements; the TLB mode (`flush`, `pcid`, `pcid+invpcid`) with
  slices that kept or dropped their entries; the FPU mode.
- **The shell.** `smp` prints it as a table; after it, the desktop logs
  `WOLFOS_SMP_REPORT` and one `WOLFOS_SMP_CORE` line per CPU on serial.
- **WolfMonitor.** Left and Right turn three pages: the machine as
  before; Processors (past eight, two to a row so sixteen fit its 34x17
  grid); Programs on CPUs (pid, name, CPU, affinity mask, moves and CPU
  share). The main page's CPU line shows the mean and the busiest past
  four processors.

## Evidence

Host tests for the shell table, each WolfMonitor page and the 16-CPU
layout; the SMP smoke parses the serial report.
