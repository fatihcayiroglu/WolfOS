# ADR-0397: Storage drivers under injected faults

## Context

The storage proofs showed refused out-of-range reads, but QEMU's disks
never fail and never stall, so the drivers' media-error and time-out paths
had not run. QEMU's blkdebug layer can fail chosen reads and hold a request
back until it is released, which makes both faults reproducible.

## Decision

### AHCI (`ahci-fault-smoke`)

1. **Media error.** blkdebug fails every read of sector 1024 with EIO. The
   driver's read is refused with PxIS.TFES and an error status (QEMU
   reports 0x41 / 0x04), no byte moves, and the port is recovered (stop,
   FIS receive on, start, AHCI 6.2.2.1); the next read of the first sector
   matches the image.
2. **Time-out.** On the driver's word the host sets a blkdebug breakpoint,
   so the next read never completes. The driver gives up without an error
   status, stops the command engine (the change in ADR-0394) and does not
   touch the buffer. The host then releases the read: blkdebug must still
   have held it, which proves the time-out was on a live command. In QEMU
   the released read is written into the buffer even with the command
   engine stopped (`late_dma=1`), so stopping the port is not enough to
   reuse a buffer: the driver resets the HBA (AHCI 10.4.3), which drops
   every command, before it brings the port up again, identifies the disk
   and reads it four times. The disk image is unchanged.
3. `reset_hba` is shared by the driver's start-up and this recovery.

## Not covered

Faults of real disks and controllers (bad sectors, firmware stalls, link
loss), which need real hardware.
