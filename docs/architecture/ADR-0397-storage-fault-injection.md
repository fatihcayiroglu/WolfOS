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

### NVMe (`nvme-fault-smoke`)

4. **Media error.** The same rule fails every read of block 1024. The
   driver's read completes with status 0x281 (Media and Data Integrity
   Errors: Unrecovered Read Error), nothing reaches the buffer, and the
   next read of the first page matches the image.
5. **Time-out.** The host holds a read back; the driver's reap times out
   (`command_timeout`) and it leaves the queues and the buffer alone. Once
   the host lets the read go, its completion entry is posted to the I/O
   completion queue (`late_completion=1`) and its data reaches the buffer
   (`late_dma=1`) after the driver gave up, so neither queue nor buffer may
   be reused before a reset. The driver resets the controller (CC.EN to 0,
   CSTS.RDY to 0, NVMe 3.7.2), clears the old queue entries, enables it
   again, makes its I/O queues again, reads the first page four times and
   shuts down normally.
6. `Queue::pending` reports a completion entry posted but not reaped. The
   polled block-device paths (boot volume, WolfFS) now give the controller
   `Frames::dma` addresses, like the driver proof, not physical ones; in
   those flavors the two are equal.

Both proofs run under P0 with a shared host runner
(`scripts/storage_fault.py`) and host tests on the real logs. The shared
kernel wait for the host is `serial::await_host`.

## Not covered

Faults of real disks and controllers (bad sectors, firmware stalls, link
loss), which need real hardware.
