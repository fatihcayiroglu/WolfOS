# ADR-0362: Calling a slice back from its AP

## Context

Desktop programs run on the application processors (APs) in slices that
end on a system call, a fault, or the AP's local APIC timer, two clock
ticks at most (ADR-0360). The desktop could only act on a running
process once its slice came back: a kill waited up to a slice, a
shared-memory grant to a running process waited, and a process that never
stopped computing could move to another CPU (ADR-0361) only if the
balancer happened to look between two of its slices.

## Decision

- **The BSP can end a slice at once.** `ap_desktop::recall(cpu)` sends a
  fixed, physically addressed IPI with vector 0xe8 from the BSP's local
  APIC to that AP's, through the same uncached local APIC page, using the
  register encoding of `ipi_layout` (xAPIC only; the AP would not be
  online in x2APIC mode). It sends only while the AP's mailbox says the
  slice runs (`GO`), and waits a bounded moment for the interrupt command
  register to be free before and after.
- **The AP takes it like its timer.** Vector 0xe8 has its own stub on
  each AP's IDT. Taken at CPL3, the slice ends with the program's
  registers saved, the boot root loaded and the trap reported as
  `Recalled`; the BSP treats it as a preemption. The AP runs its own code
  with interrupts off, so the IPI can only be taken from CPL3. A recall
  that lands just after the slice ended stays pending and ends the next
  slice early, which costs one slice and nothing else.
- **Three uses**, each at most once per slice:
  - a kill of a process running on an AP calls its slice back, and the
    process ends as soon as it is back;
  - a shared-memory grant to a process running on an AP calls it back;
    the process is held off its AP until the grant is served;
  - when the balancer wants a move from an AP but every candidate there
    is running, it calls one back, and moves it on the next pass. It
    prefers a process that is waiting (asleep or on a call), then one
    that is ready between slices, so a recall is the last resort.
- **Evidence.** `WOLFOS_APP_RECALL pid= cpu= why=` when an IPI is sent,
  `WOLFOS_APP_RECALLED pid= cpu=` when an AP reports a slice it ended
  for one. The desktop session smoke (QEMU, `-smp 2`) requires at least
  one recall taken at CPL3, and spin, killed while running on AP 1, to be
  called back for the kill and take it before its exit.

- **A slice alone on its AP goes on.** The first CI run showed why a
  recall rarely found a slice running: an AP ended each two-tick slice
  and then waited, idle, for the BSP to order the next one, and the BSP
  orders only between its own work (a repaint under emulation takes far
  longer than a slice). Spin ran 6 ticks in its whole life. Now the BSP
  sets the mailbox's `keep` flag on each pass while nothing else needs
  that AP: no other process placed on it is ready, no retirement round
  waits (rounds take the AP between slices), the slice was not called
  back and its process is not being killed or held. With `keep` set, the
  AP's timer stub re-arms the timer and returns to CPL3 through `iretq`
  on the same root and ticket, without coming back to the BSP. Anything
  that needs the AP clears the flag (the slice then ends at its next
  clock interrupt) or recalls it (it ends at once). Spin now runs for the
  whole time it lives, and its kill always finds it running.

## Consequences

The desktop no longer waits for a slice to end to kill, grant to or move
a running program. This is emulator evidence only.

Left for later: recalling several APs at once with one broadcast, x2APIC,
and weighing the balance by how busy each CPU is rather than by how many
processes it holds.
