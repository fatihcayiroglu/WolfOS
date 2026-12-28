# ADR-0476: Files are read after a cut

## Context

A power cut leaves WolfFS whole: a commit names new blocks only after they are
on the disk. What a disk did wrong meanwhile was found only by `disk check`,
which nobody types after a crash and which held the desktop until it was done.

## Decision

- **A closed volume says so.** Leaving the session commits the directory once
  more with a `CLEAN` bit in the superblock; the next change takes it back.
  Kernels from before this read an impossible length, skip that slot, and mount
  the other one, which has the same files.
- **One that was not closed is read by itself** after the desktop has started:
  every file against its checksum. The status bar and `WOLFOS_DISK_CHECK` say
  how that went. Leaving before it is done leaves the volume unmarked, so the
  next start reads it again.
- **In steps.** The check, and `disk check` with the kernels of an installed
  disk, reads 64 KiB at a time, waits for nothing, and gives way to whoever else
  wants the disk. A file that changes meanwhile is read anew.

- **A share for the disk.** Under load the desktop waited up to 20 ms for each
  file, one after the other, and looked at a busy disk for up to 10 ms each time
  round: programs' sound calls came too late and a recording lost input. Now,
  after a wait without result, nobody waits again for four times as long.

## What stays

What a flush has confirmed stays if the disk keeps its word:

- Data and directory are flushed before the superblock that names them, and that
  one before the change counts as kept. NVMe and AHCI disks with a volatile
  cache get FLUSH, and FUA where they have it (ADR-0473); IDE gets FLUSH CACHE.
- A change that was not confirmed is wholly there or not at all.
- WolfOS can't tell a disk that lies about a flush, a write torn within a sector,
  or bits that rot in a file nobody reads. Checksums find such damage, they do
  not mend it: there is one copy of each file.

## Evidence

- Host tests: a cut at every write, now of the closing commit too; the check in
  steps, with damage and with changes while it runs; kernels from before the bit.
- `scripts/qemu_desktop_slow_disk_smoke.py`: after a cut with writes waiting the
  files are read and whole; one damaged by a bit is counted.
- `scripts/protected_desktop_load_smoke.py`: NVMe and SATA behind the remapping
  unit. While a tone plays, files are read, copied, fetched and recorded; then the
  machine is killed as it writes, and every file is whole.

MEASURED
