# ADR-0434: The desktop's files on NVMe and SATA disks

## Decision

- The desktop kept files only on a legacy IDE disk moved by the CPU. The NVMe
  driver (ADR-0383) and the AHCI driver (ADR-0385) now lend it their disk, one
  512-byte block a command (`desktop_disk.rs`).
- Both do DMA, so this happens only inside the VT-d proof they already had
  (ADR-0395), as for sound and Ethernet: each frame mapped with the least access
  its role needs, the desktop run on the live controller until `halt`, then the
  denied reads outside the domain and at a revoked buffer, and the shutdown.
  The flavors are `nvme-desktop-smoke` and `ahci-desktop-smoke`; a normal boot
  admits neither controller.
- The driver's own pattern test, which overwrites blocks, does not run there.
  The probes read the first page, whatever it holds, and compare it with the
  same page read just before them.
- A disk without a volume is left alone until `disk format`.
- A command the disk refuses fails that file operation only. One that never
  completes ends the use of the disk: its buffers may still be written, so the
  driver is not asked again and the proof fails.

## Evidence

`make desktop-disk-iommu-smoke`, four boots of one image for each controller:
a blank disk not touched, then formatted and written; mounted with its keyboard
layout and its program, and QEMU killed after a write; whole by `disk check`,
then one write failed by QEMU's blkdebug, which cost one command and nothing
else; and every file there at the end. The driver's command count equals what
the desktop asked for plus the proof's four, and the host finds the files on the
image.

## Limits

- QEMU 8.2.2's controllers only. No physical disk or remapping unit was tried.
- Block sizes other than 512 bytes are refused. One command at a time, polled,
  with one bounce buffer: correct, not fast.
- Killing QEMU loses what the guest had not sent, not what a disk's own cache
  held; flushes are sent and counted, and their effect on hardware is not shown.
- A disk that stops answering is not reset and brought back under the desktop.
