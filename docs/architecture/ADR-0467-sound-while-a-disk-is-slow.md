# ADR-0467: Sound goes on while a disk is slow

## Context

The desktop's disk drivers wait for each command (ADR-0434). While they did,
nothing else ran on the first processor, and no program's call was answered.
The sound device's ring and a program's queue hold about 127 ms together. A
save is many commands, and one that took longer left a gap in every sound.

`protected-desktop-smoke` failed on main for this (run 52350678722): the first
processor was away for 156 ms while a recording was saved, and `play` ended
with 7, "ran dry". A host whose `fdatasync` takes 60 ms shows it every time.

## Decision

- **The wait serves sound.** The NVMe and AHCI drivers call
  `keep_sounding` while they wait. If a sound is open and the disk has had the
  processor for two ticks, programs get one tick: they run, on every
  processor, and the mixer is fed.
- **Only audio calls are answered there.** Any other may need the disk that is
  busy, or the desk, which waits for it. They are answered after the disk, as
  before.
- **Never inside the process table.** Whoever walks it holds interrupts off, and
  then nothing is served.
- Without a sound open a disk has the processor for itself, as before. With
  one, it keeps at least two thirds of it.

Longer queues were the other way. They only move the limit, and every sound
and every change of volume would be heard later.

## Evidence

QEMU, `make protected-desktop-smoke`: two boots more, with an NVMe and with a
SATA disk held to 40 writes a second. A recording is saved while a tone plays,
and the host's recording has every sample of the tone. The kernel before this
change fails there. With `fdatasync` held up for 200 ms at a time the tone was
whole too.

## Limits

- Windows, files and the network still wait for the disk; the drivers do not
  take turns with the desktop.
  ADR-0471 changes this for saves.
- Only the flavor with a disk and a sound device behind VT-d has both. Normal
  boot admits neither (ADR-0435).
- No physical disk or sound device was tried.
