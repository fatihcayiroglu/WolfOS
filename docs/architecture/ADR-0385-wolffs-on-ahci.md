# ADR-0385: WolfFS on a SATA disk through the AHCI driver

## Context

ADR-0384 brought up the native AHCI driver core as a QEMU proof. WolfFS
already ran on NVMe (the WolfFS NVMe proof) and on the desktop's RAM disk,
but no SATA disk carried a volume.

WolfFS's write path was compiled for the desktop, the WolfFS NVMe proof and
host tests, each named in 44 `cfg` lists in `wolffs.rs`. A third writer
would have made every one of those lists longer.

## Decision

1. **One cfg for WolfFS's writers.** `build.rs` sets `wolffs_writer` for the
   desktop, `nvme-wolffs-smoke` and `ahci-wolffs-smoke`; `wolffs.rs` gates
   its write path on `any(test, wolffs_writer)`. The set of builds that
   compile the write path is otherwise unchanged; items only the NVMe proof
   uses keep their own gate.
2. **The AHCI driver's session is shared.** `ahci_driver_smoke::session`
   finds, maps, resets and identifies the disk, runs a body on the started
   port and always stops it. The driver proof and the WolfFS proof are two
   bodies. A command the disk refuses is printed with the port's interrupt
   status, task file and bytes moved.
3. **`ahci-wolffs-smoke`**: WolfFS's block device is one 512-byte sector
   per polled command, with FLUSH CACHE EXT as its flush. Over three boots
   of one image, the first boot formats a volume and writes three files.
   The second boot checks them, removes one, writes one, rewrites one,
   makes a directory and moves a file into it. The third boot checks what
   is left and writes nothing. Every boot mounts again before it reports.
   After each boot the validator finds the superblock and every file's
   blocks on the image itself, and that the third boot left the image
   unchanged.

## Consequences

- WolfFS runs on NVMe and on SATA through native drivers, in QEMU.
- The SATA path is polled, one sector a command, with no IOMMU domain:
  emulator evidence only, and `native_binding_available` stays false.
  Running the AHCI function behind VT-d, as the NVMe IOMMU proof does, is
  later work.
- QEMU's SATA disk has no volatile write cache to lose, so the cache
  ordering WolfFS relies on is covered by host tests only.
