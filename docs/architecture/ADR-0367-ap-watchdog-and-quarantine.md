# ADR-0367: Watching APs and taking a dead one out of use

## Context

A program's slice on an AP ends only when the AP comes back. An AP that
hangs, with interrupts off or in a loop, would hold its program forever
and stop every TLB round that waits for it; nothing noticed.

## Decision

- **A heartbeat.** Each AP counts in its idle loop, while it waits for a
  slice to be let run, and at every trap from CPL3 (a live AP running a
  program takes its timer at least every two ticks).
- **The watchdog.** On every pass the BSP compares each online AP's
  heartbeat with the last one seen. After `STALL_TICKS` (300 ticks, far
  longer than a slice, so a vCPU the host was slow to run is not taken
  for dead) without a beat it calls a running slice back
  (`WOLFOS_SMP_CORE_STALL`); after as long again it takes the AP out of
  use (`WOLFOS_SMP_CORE_FAULT cpu= state= pid=`).
- **Out of use.** Nothing new is placed, ordered or flushed there; its
  programs that are between slices move to CPUs their affinity allows.
  The program whose slice it held ends as `CpuLost` (exit -2) without
  freeing anything: its owner is forgotten, its frames, identifier and
  slot are kept for good (`WOLFOS_APP_LEAKED why=cpu_fault`), because the
  AP may still run it. A TLB round that waits for that AP never
  completes, so its program's frames are kept for good too; a barrier
  the AP was handed stays where it is. Memory is never freed without a
  proven flush.
- **Reporting.** The processor report and WolfMonitor show the AP as
  `fault`, and the shell says a program "stopped: its CPU stopped
  answering".
- **Testing.** The `desktop-ap-stall` flavor is the desktop with one
  fault added: AP 2 stops answering, with interrupts off, at its
  twentieth trap from CPL3.

## Evidence

In QEMU (`-smp 4`, the stall flavor) the SMP smoke requires AP 2 called
back, then taken out of use while running, its spin ended as lost with
its frames kept, nothing placed there afterwards, the other programs
finishing and the report showing it as a fault. Emulator evidence only.

## Consequences

A quarantined AP is never brought back, and its leaked frames and slot
stay until reboot. An AP that hangs with no program is noticed the same
way.
