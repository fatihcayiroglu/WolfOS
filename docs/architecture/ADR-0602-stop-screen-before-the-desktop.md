# ADR-0602: Saying why on the screen before the desktop starts

Status: accepted.

## Context

When WolfOS stops itself it shows why, with the last lines of its log, and starts again
up to three times (ADR-0526). That screen was given to the kernel only once the desktop
had found its display, so everything that stopped the boot before (ACPI tables refused,
a local APIC that could not be checked, too little memory for the desktop) left the
screen as the bootloader had it. A physical computer rarely has a serial port, so the
person saw nothing at all.

## Decision

- As soon as the kept log exists (right after the physical memory manager), the boot
  framebuffer is given to it when it is 32 bits with 8:8:8 masks, the only format the
  screen is drawn in. From then on a stop shows the same screen as one in the desktop:
  what happened, the last lines of the log, and the count down to the next start.
- The desktop gives its own screen later, as before.
- Nothing else changes: what stops the boot still stops it.

## Evidence

- QEMU: `qemu_desktop_stop_smoke.py` adds a machine with a second MADT, which the ACPI
  walk refuses before the desktop. The screen is the stop screen (over 70 % of it in
  its colour), the machine starts again twice and waits after the third stop. Built
  without this change the same run shows 0 %.
- No physical computer has been stopped this way.

## Limits

- A stop before the kept log exists (no HHDM, the memory map refused) or a framebuffer
  in another format still shows nothing.
- The ACPI walk stays strict: a table it cannot read stops the boot. Whether real
  firmware's tables pass is not known; the screen now says which one did not.
