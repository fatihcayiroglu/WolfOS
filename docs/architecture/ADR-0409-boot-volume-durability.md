# ADR-0409: Durable boot-volume record and update barriers

Require a real flush operation on every boot-volume BlockDevice
implementation. Storing the alternate boot selection/record copy
must write and flush before reporting success. Reject a source copy
index other than zero or one.

The existing host signed-update installer clears and flushes the
inactive slot's record before overwriting any image bytes. Flush the
complete image before verifying read-back and publishing a new
staging record; publication is itself flushed. A barrier failure
returns an explicit error. A volatile-cache model simulates power
loss at every barrier and verifies that the confirmed slot remains
bootable and no partially written update is staged.

68 local boot-volume tests and the 313 recovery / 127 recovery-data
tests passed. The QEMU NVMe boot-volume/recovery
read-only adapter deliberately rejects both writes and flushes and
reports attempted modifications. That existing QEMU test passed
including exact user commands and reconstruction of a 70,003-byte
recovery archive. The test-only signed-update installer is not a
production WolfUpdate path: no production trusted key is provisioned,
no write-enabled deployment is claimed, and no physical hardware
verification has been performed. Preserve the existing DMA security
gates and read-only recovery guarantees.
