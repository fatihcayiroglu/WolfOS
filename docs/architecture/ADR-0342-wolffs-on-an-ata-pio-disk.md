# ADR-0342: WolfFS on an ATA PIO disk, formatted only on request

## Context

Since ADR-0335 the desktop's files live in WolfFS on a RAM disk: settings,
documents and installed programs are gone after a reboot. WolfOS has no
disk driver that can run without DMA, and production DMA stays denied
until every IOMMU isolation and revocation gate is met. AHCI and NVMe move
data only by bus mastering, so neither can be used yet.

## Decision

- `ata_pio` drives the primary channel of an IDE controller in
  compatibility mode (ports 0x1F0–0x1F7 and 0x3F6) with port I/O only:
  IDENTIFY, READ SECTORS, WRITE SECTORS and FLUSH CACHE, polled, LBA28,
  with nIEN set so the channel never raises IRQ14. It never touches the
  bus-master registers, so it needs no IOMMU. Every wait is bounded and a
  device error, a missing device or an ATAPI signature is refused.
- The channel is probed only when PCI reports a mass-storage IDE function
  whose primary channel is in compatibility mode (class 01, subclass 01,
  programming-interface bit 0 clear). Elsewhere the ports are left alone.
- `wolf_files::Files` now sits on either the RAM disk or a `wolffs::Disk`.
  At boot the desktop mounts WolfFS from the disk if it holds a valid
  volume; otherwise the disk is kept aside and the desktop stays on the
  RAM disk.
- A disk is formatted only by the shell's explicit `disk format`, and only
  if its first 64 blocks are all zero. A disk with any data is refused
  and never written. `disk` shows where the files live. The RAM disk's
  files are not copied.
- Writes keep WolfFS's ordering: data and the directory, flushed, before the
  superblock slot that names them, then a flush, alternating slots, so power lost at
  any write leaves the previous generation mountable (ADR-0303). Each
  sector write waits for the device, and every WolfFS flush is a
  FLUSH CACHE that must complete without error.

## How long a wait lasts (added with ADR-0437)

Waits used to end after a fixed number of status reads, about a second.
A disk that takes longer to flush, which a busy host or a drive with a
full cache does, was reported as failed: `disk update` was refused though
nothing was wrong. A wait now lasts 30 seconds of the desktop's clock.
Before that clock runs, 60 million reads end it. A disk that did not
answer in that time is not waited for again until it is ready.

## Evidence

- Host tests run the driver against a model device (IDENTIFY, reads,
  writes, flush, refusal of errors, ATAPI and a missing drive) and
  `Files` against a RAM-backed disk across a simulated reboot.
- `make desktop-disk-smoke` boots the normal ISO twice on QEMU q35 with a
  `piix3-ide` controller and a blank 8 MiB raw image. The first boot
  leaves the disk alone until `disk format`, then saves a layout,
  installs `hello` and writes a file; the host checks the image holds the
  superblock and the file's bytes. The second boot mounts the volume at
  once, restores the layout and runs `apps/hello.elf` from the disk at
  CPL3 to exit 0.

This is emulator evidence only. No physical disk has been tested, and
the driver is never pointed at a disk the shell was not asked to format.

## Consequences

- Persistence works today wherever a legacy IDE channel exists, which
  covers QEMU and older or compatibility-mode controllers. Modern
  machines need AHCI or NVMe, which wait for verified DMA isolation.
- Only the primary master and the first 128 GiB (LBA28) are used.
- Polled PIO is slow; it is meant for settings, documents and small
  programs, not bulk data.
