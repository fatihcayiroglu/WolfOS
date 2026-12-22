# ADR-0360: Desktop programs on the application processors

## Context

Until now the desktop ran every Ring 3 program on the boot processor
(BSP), preempted by the PIT at 100 Hz (ADR-0346), while the application
processors (APs) were started, checked and parked. The feature smokes
already showed CPL3 on an AP, per-CPU address-space tickets and the
local APIC timer, each in isolation. The roadmap asks for programs to run
on the APs under the desktop: preemption there, placement across cores,
safe ends and reclamation, and WolfMonitor showing each core's use.

The address-space owner (`ActiveAddressSpace`) refuses a plain retirement
once more than one CPU may hold a process's translations; that path needs
a complete TLB shootdown round, which the desktop does not run yet.

## Decision

- **Slices are ordered through mailboxes.** Each AP the desktop uses (at
  most three, `kernel/src/ap_desktop.rs`) has a mailbox the BSP fills:
  IDLE → ORDERED (BSP: root and frame) → LOADED (AP: loaded the root and
  reports the CR3 it reads) → GO or ABORT (BSP, after `confirm_active`
  with that CR3) → DONE (AP: back on the boot root, with the trap and the
  frame) → IDLE (BSP, after `acknowledge_quiescent`). Every handover is a
  Release store read with Acquire; the side that does not own the frame
  never touches it.
- **A process is pinned to one CPU for its whole life**, chosen when it
  starts: the online AP with the fewest live processes, the lowest on a
  tie, or the BSP when no AP is online. The BSP keeps the desktop itself.
  This is load balancing by placement. With one CPU per address space,
  retirement stays exact without a shootdown: each slice ends with that
  CPU loading the boot root, which drops the process's non-global
  translations, and page tables change only while the process runs
  nowhere. Moving a running process between CPUs needs shootdown rounds
  and is left for later.
- **The AP enters CPL3 itself.** Each AP gets its own TSS RSP0 (16 KiB),
  user segments in the BSP's GDT order (so the same selectors mean the
  same here, and the AP goes online only if they match), INT 0x80 at DPL3,
  its local APIC timer and a spurious vector. The trap entries save the
  frame to the mailbox, load the boot root and return to the slice loop.
  A CPL3 #DE, #UD, #GP or #PF ends the slice as a fault the BSP reports;
  any trap the AP cannot account for halts that AP, never the desktop.
- **The AP's own timer preempts.** The local APIC timer is one-shot,
  divide by 16, vector 0xe6, timed against the desktop's PIT clock once,
  before the AP goes online. An AP that cannot be timed, that runs in
  x2APIC mode, whose LAPIC identity or base differs, or that is not given
  a mailbox, never goes online; its programs then run on the BSP. A slice
  is two ticks.
- **The BSP serves every system call** with the same code as before
  (`serve_syscall`, taken out of the INT 0x80 gate). A call it answers at
  once (a byte written, the pid, the clock) sends the process straight
  back, up to 64 in a row, with the BSP waiting a bounded moment for each
  handover; a call the desktop answers, a sleep or a preemption ends the
  slice, and the AP's next one is ordered on the BSP's next pass.
- **Ends are safe.** A kill of a process that is on an AP at that moment
  marks it; it ends when its slice comes back, within one slice. A shared
  memory grant to a process that is running on an AP waits until it is
  not, and that process is not ordered again until the grant is served. Ends retire the owner and
  reclaim every frame as on the BSP; if retirement were ever refused the
  frames would be kept (a leak), never freed while in use.
- **Each core's use is counted.** The BSP's clock tick counts, per CPU,
  the ticks spent running a program. WolfMonitor shows the share of each
  core since its last sample on its CPUs line, the boot processor first
  (`2  12/85%`).
- **Evidence.** The kernel logs `WOLFOS_SMP_DESKTOP_PREPARED ok= cpus=
  aps=`, each AP's `WOLFOS_SMP_DESKTOP_AP cpu= online=1` once, and
  `WOLFOS_APP_CPU name= pid= cpu= slices=` right before each exit. The
  desktop session smoke (QEMU, `-smp 2`) requires the AP online before
  the first program, every program to run on it, and spin, which never
  yields, to get more than one slice there.

The program ABI is general registers only (`-mgeneral-regs-only`, and a
soft-float Rust target), so no floating-point state is switched.

## Consequences

Programs run in parallel with the desktop on every AP that passes its
checks, each preempted by its own core's timer, and WolfMonitor shows how
busy each core is. This is emulator evidence only; no physical machine
has run it yet.

Left for later: moving processes between cores (needs shootdown rounds
and a migration protocol), a system call served on the AP itself rather
than by the BSP (each costs up to one BSP slice of latency now), PCID,
x2APIC, more than three APs for the desktop, and CPU hotplug.
