# ADR-0467: A normal boot uses its disk, network and sound

## Context

The drivers for NVMe, SATA, the Intel 82574L and HDA ran together behind
VT-d, each device in a domain of its own, but only in a build made for the
proof (ADR-0435). Whoever started the normal ISO had none of them: files in
memory, no network, no sound.

## Decision

- **The normal build ends its boot in that session.** The same code claims
  the unit, refuses every device's DMA, attaches each device with the least
  access its driver needs, and turns its bus mastering on only when the
  evidence read back from the unit permits it (ADR-0200). There is no second,
  weaker way in, and no switch that skips a step.
- **What may be used is decided before anything is touched.** The machine
  needs exactly one DMAR unit, no memory its firmware reserves for a device's
  DMA, no PCI bridge, and firmware tables made by a maker whose machine the
  drivers were tried on. Today that is QEMU alone. Otherwise the log says why
  (`WOLFOS_DEVICES_NOT_USED`), every device stays as the firmware left it and
  the desktop runs as before.
- **Provoked faults stay in the proof.** Its flavor still has each device
  write where it must not, and requires the unit to refuse. A normal boot
  does not aim devices at foreign memory; it requires that no fault happened.
- **Devices are let go before the machine is.** `poweroff` and `reboot`, like
  `halt`, now end the desktop, stop each device, revoke its mappings, detach
  its domain and shut the unit down, and then act. Before, the machine went
  away under running drivers.

## Evidence

`make desktop-devices-smoke` with the normal ISO in QEMU. On a blank NVMe
disk a page is fetched and a sound recorded while a tone plays; the host finds
both in the image and the whole tone in its recording, and the machine powers
itself off after the last device. The same image on a SATA disk beside the
network has the files, and restarts. Without a unit, with firmware tables of
another maker (`x-oem-id`) and with a PCI Express root port no device is
touched and the image does not change. `make protected-desktop-smoke` keeps
the refused writes.

## Limits

- QEMU only. No physical machine's devices are used: real ones have bridges,
  mostly several units, and drivers that were never tried there. Each of
  these is a refusal, not a guess.
- AMD-Vi has single-driver proofs but no such session. USB came with
  ADR-0468.
- One device of a kind on bus 0, attached before the desktop starts. The
  drivers poll, and a disk moves one 512-byte block a command.
