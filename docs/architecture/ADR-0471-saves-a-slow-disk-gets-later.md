# ADR-0471: Saves a slow disk gets later

## Context

Every save waited for the disk, and the desktop waited for the save. ADR-0467
kept sound going meanwhile; windows, the pointer and the network stood still.
On a disk held to 8 writes a second, copying one small program held the
desktop for 2.3 seconds.

## Decision

- **A queue between WolfFS and the driver** (`wolfos_model::write_behind`).
  Writes and flushes reach the disk in the order they came, one command at a
  time, and no write passes a flush. So at any moment the disk holds what it
  would have held had WolfFS waited, and a power cut leaves a whole volume.
- **A flush is still waited for, up to two ticks** (10 to 20 ms). A quick disk
  is done by then: the save is on it, and a refusal fails that save alone, as
  before.
- **After that the flush is promised** and the desktop's loop carries the
  queue out. A refused write is then tried four times. If it stays refused
  nothing more is written, what follows would name blocks that are not there,
  and the user is told. Reading goes on.
- **Reads** see what waits. Others wait for the command under way only.
- **`disk sync`** waits for the queue, and so do `disk check`, `halt`,
  `poweroff` and `reboot`.
- NVMe, AHCI and the IDE driver start a command and are asked later whether it
  has ended. NVMe and AHCI take up to 8 neighbouring blocks in one.

## What this gives up

On a slow disk "saved" no longer means "on the disk". A power cut may lose the
last saves, whole ones, never half of one. Other systems do the same.

## Evidence

- Host tests of the queue: order, a full queue, reads, a refusal before and
  after the promise, a lost controller.
- `scripts/qemu_desktop_slow_disk_smoke.py`, normal boot, 8 writes a second:
  the copy holds the desktop for about 0.13 s, 2.3 s before; power cut with
  writes waiting; superblocks refused after the promise.
- `make protected-desktop-smoke`: NVMe and SATA at two commands a second. A
  tone stays whole and a page is fetched while the disk is still writing. The
  limit was 40 blocks a second; with 8 blocks a command that was no longer
  slow.
- `make desktop-disk-iommu-smoke` cuts the power after `disk sync` now.

## Limits

- Reading a file still waits for the disk, and so does a save when 4 MiB wait
  already. Sound goes on then (ADR-0467); windows and the network do not.
- One command at a time, seen to by polling: at most one tick passes between
  two commands on a disk slower than the desktop's look at it.
- QEMU's disks only.
