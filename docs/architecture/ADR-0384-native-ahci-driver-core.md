# ADR-0384: Native AHCI driver core

## Context

WolfOS drives NVMe natively (`nvme_driver_smoke`) and reaches IDE disks through
the PIIX3 legacy ports (ADR-0342), but had no driver for AHCI, the interface most SATA
disks on PCs sit behind. On the q35 machine, as on most Intel
chipsets, the AHCI controller is built in, and the CD-ROM the system booted
from is one of its ports.

## Decision

1. **Layout first.** `kernel/src/ahci_layout.rs` holds the register
   offsets, bit positions, command header, PRD entry, Register Host to
   Device FIS and IDENTIFY DEVICE decoding as pure functions with host tests.
   Encodings come from the AHCI specification, revision 1.3.1, Serial ATA
   revision 3.x and ATA/ATAPI Command Set ACS-3; none is inferred from what
   a controller returns.
2. **A QEMU proof flavor** (`ahci-driver-smoke`), like the NVMe driver core.
   The BSP, with interrupts off:
   - sets AHCI mode and resets the HBA, which stops every port firmware left
     running, including the boot CD-ROM's;
   - refuses an HBA that needs a BIOS handoff or staggered spin-up, rather
     than guess at either;
   - finds the one SATA disk among the ports with a link, by the signature
     the device sends once FIS receive is on, and leaves the other ports
     stopped;
   - identifies the disk; reads, writes, flushes and reads back; issues four
     commands with one PxCI write; has a read past the end refused by the
     device with nothing moved; recovers the port as section 6.2.2 says
     (stop, clear errors, restart); and uses all 16 command slots it set up
     twice;
   - stops the port, clears bus mastering, unmaps ABAR and returns every
     frame.
3. **The host checks the disk.** `scripts/ahci_driver_smoke.py` writes the
   patterns into the image, and after QEMU exits finds the kernel's page in
   it and nothing else changed. The page patterns now come from one place,
   `wolfos_model::disk_pattern`, which the NVMe proofs use too.
4. **P0 runs it** on every change.

## Consequences

- Commands are polled and one port is used. Interrupts (MSI on the ICH9
  AHCI), NCQ, more than one disk, hot plug, port multipliers and a block
  device for WolfFS and the VFS are later work.
- This is a proof flavor, not production binding: the controller's DMA goes
  to kernel frames without an IOMMU domain, so
  `driver_security::native_binding_available` stays false and production
  DMA stays denied.
- Only QEMU's ICH9 AHCI has run it. It has not been run on real hardware,
  so AHCI support is not complete.
