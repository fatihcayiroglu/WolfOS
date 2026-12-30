# ADR-0604: A live start that touches no disk of the machine's

Status: accepted.

## Context

The normal ISO is also how WolfOS is tried from a USB stick (ADR-0600). Its desktop uses
a persistent disk where it finds one: the legacy IDE channel's primary disk through ATA
PIO (ADR-0342), or an NVMe, AHCI or USB disk behind a remapping unit. A WolfFS volume
there is mounted and written, and a blank disk is formatted when the person types
`disk format`. Many older PCs run SATA in IDE mode, and VMware and VirtualBox offer IDE
controllers, so trying WolfOS could write to a machine's own disk. The person trying it
asked that the machine's disks never be written.

## Decision

- A `live-usb` flavor is the normal desktop built with the `live-usb` feature. Its desktop
  keeps to the RAM disk: the legacy IDE channel is not probed at all (the ATA PIO driver
  is not even built in), and a disk a driver behind a unit offers is not mounted. It says
  `WOLFOS_LIVE_NO_DISK offered=` and `disk format` finds no spare disk.
- Nothing else changes: USB input behind a unit, the display, the network and sound are as
  in the normal desktop.

## Evidence

- QEMU: `live_usb_smoke.py --live` boots the live ISO from a USB stick under SeaBIOS, OVMF
  and OVMF with VT-d beside a SATA and an NVMe disk of another system, and on a PIIX
  machine whose IDE primary master holds a WolfFS volume, and one whose disk is blank and
  is asked to be formatted. Every disk hashes the same afterwards. The normal ISO, on the
  same two IDE machines, changes the disk both times.
- No physical computer has run it.

## Limits

- Firmware may write to a disk on its own (boot order, NVRAM) before WolfOS runs; nothing
  WolfOS does can prevent that.
