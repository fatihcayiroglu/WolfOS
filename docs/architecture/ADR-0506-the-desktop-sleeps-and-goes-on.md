# ADR-0506: The desktop sleeps and goes on

## Context

ADR-0416 proved that a kernel without anything open can go to S3 on QEMU and
come back. The desktop could not: it has application processors, a remapping
unit, disks, a network, sound and USB devices at work, and programs. S3 takes
the state of all of them away; only RAM stays.

## Decision

- **A device comes back the way it starts.** The session runs on a guarded stack
  of its own, called by the innermost driver. To sleep it goes back to the
  drivers as if it had ended (`kernel/src/desktop_sleep.rs`): each stops its
  device, every domain is taken down and the unit is shut, with the same proofs
  as before switching off. After waking the unit and each device are opened anew
  and the session goes on with the new ones. No driver has a second way to
  begin, and nothing masters the bus while its translations are gone.
- **What survives and what doesn't.** Programs, windows and unsaved text stay.
  What is played, recorded or filmed ends, connections end, and the network asks
  for its address again, as after a cable was pulled. What the user decided
  about the network and the microphone stays.
- **Processors.** Their programs' slices end, then each application processor
  keeps its registers, page tables, FPU and APIC state in a page of its own,
  writes back its caches and halts. Waked by INIT and SIPI through the
  trampoline of ADR-0416 it goes on in the same loop. One that does not come
  back is taken out of use like one that stalls (ADR-0367), and the user is told.
- **The clocks go on, not back.** Time-stamp counter and HPET start at zero after
  S3; both are corrected by what they had reached. The time of day is read anew.
- **A volume in memory is only written to the disk it came from.** Everything
  promised is on the disk before the machine sleeps. The two superblocks are read
  then and again after waking; if they differ, or can't be read, someone else
  wrote to it or it is another disk: it is neither read nor written any more, and
  the user is told.
- **Ways to it.** The command `sleep`, and `power lid sleep` or WolfSettings for a
  closed lid: once for each time it is closed for five seconds, so a machine that
  is woken under its lid stays awake. The press that wakes the machine does not
  switch it off.
- **It refuses rather than tries.** A sleep that fails takes unsaved work with it.
  WolfOS sleeps only where this was tried: tables made by QEMU, an ICH9, no PCI
  bridge, a display adapter it can set again, a local APIC, firmware with `\_S3`.
  Anywhere else `sleep` says why not and the machine goes on.

## Evidence

`make desktop-sleep-smoke` on QEMU q35, whose processors and devices are all
reset by S3: behind VT-d and behind AMD-Vi, after each of two sleeps a program
runs on, a page is fetched onto the NVMe disk, a tone is heard sample for sample,
the volume is sound and a USB keyboard typed it all; desktops of 1, 2, 4, 8 and
16 processors with programs, every processor back at work; an image changed while
the machine slept is byte for byte what the change left; a lid closed once is one
sleep; without S3, or with a bridge, it refuses. `make acpi-s3-smoke` still proves
the registers one by one.

## A processor that came too late

On a busy host about one wake in seven lost its second processor. The firmware
starts all processors itself when the machine wakes. One that had no turn since
then took the firmware's INIT and the kernel's for a single one, went where the
firmware's start-up IPI had sent it, found nothing there any more, and a second
start-up IPI does not reach a processor that runs. Now each of four tries begins
with an INIT; none is sent to a processor that already took its state back, whose
stack is then in use. The wait looks at memory instead of writing to ports, which
kept QEMU's one lock from the processor waited for, and is timed by the HPET. 60
of 60 wakes beside three busy loops kept every processor.

## Limits

**QEMU only. On a physical machine WolfOS refuses to sleep**, for want of any
that it was tried on: chipset registers beyond the ICH9's, bridges, graphics
without its firmware's help, MTRRs and microcode that firmware should bring back
are not handled. The machine can't be woken by the network or by USB. QEMU always
reports the power button as what woke it. Hibernation is ADR-0509.
