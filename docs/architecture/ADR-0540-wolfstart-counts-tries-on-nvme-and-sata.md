# ADR-0540: WolfStart counts tries on NVMe and SATA disks

## Context

A new kernel starts only after WolfStart has written down the try (ADR-0459),
and WolfStart could write through the legacy IDE ports only. On a machine
without them, which is every newer one, `disk update` said that the next start
would have the new version, and the next start had the old one, for ever.

## Decision

- WolfStart writes to NVMe disks and to SATA disks behind AHCI too. The part
  that drives them, `model/src/start_disk.rs`, has no unsafe code and is tested
  against controllers in software. It gives one command at a time, without
  interrupts, for one block of 512 bytes, and flushes.
- `start/src/controllers.rs` lets it reach the registers: a window of its own in
  the page tables, uncached, and seven pages below 4 GiB from the usable part of
  the memory map. Before the kernel starts the controller is stopped, its bus
  mastering is off, the window is gone, and the pages are free again.
- It looks for the disk by the identifier Limine tells and by the record, and
  writes to no other.
- Everything ends after a number of waits, for there is no clock yet. If no
  disk takes the write, the kernel on trial is not started, as before.

## Evidence

Host tests write, flush and read back on both kinds, and leave a controller
alone that never gets ready, never answers, fails, refuses writes, or has other
blocks. In `scripts/qemu_desktop_install_smoke.py` one disk is started behind
AHCI, NVMe and AHCI again, each time with the new kernel, and then the previous
one comes back, as its three tries are used up. `measured_start_smoke.py` updates
an NVMe disk under UEFI. A disk WolfStart has no driver for still keeps its old
kernel.

## Limits

- WolfStart itself comes with `disk install` or `disk trust`, not with an update:
  disks installed before keep the one that does not write.
- The first namespace, blocks of 512 bytes. No RAID mode, VMD, USB or virtio.
- If the firmware leaves an IOMMU on, the write fails and the old kernel starts.
- No physical disk was tried.
