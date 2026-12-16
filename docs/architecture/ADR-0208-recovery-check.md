# ADR-0208: A Recovery command that checks every file on the data partition

Status: proposed (draft PR, awaiting human review)

## Context

WolfOS Recovery can list the files on the data partition (`files`) and
print a small text file (`show NAME`). `show` checks one file's CRC, and
only for files of at most `SHOW_MAX` bytes. A person in Recovery had no
way to learn whether their larger files, or all of them at once, were
still intact. ADR-0207 added `Volume::verify`, which reads every committed
file a block at a time and reports each one whose checksum does not hold,
but nothing in Recovery called it.

## Decision

Recovery gains a `check` command. It mounts the data partition's WolfFS
volume afresh, as `files` and `show` do, and calls `Volume::verify`
through a new `UserFiles::check`. Every file is read, whatever its size.

- Each file that fails is named on its own line: "NAME does not match its
  checksum." for a CRC mismatch, "NAME could not be read." for a block the
  device would not read. The check goes on to the next file.
- The last line counts the files and bytes and gives the volume
  generation, then either "all match their checksums." or "N damaged or
  unreadable. Recovery changed nothing."
- An empty volume says "The data partition has no files." A volume that
  cannot be checked at all gets the same words `files` gives: no data
  partition, unreadable, not formatted, or damaged.
- Nothing is written, flushed or repaired. The partition wrapper still
  refuses and counts every write, so the command cannot change the volume,
  a system slot or the boot record. WolfFS keeps one copy of each file,
  so there is nothing to repair from.
- `check` takes no argument, and like the other data commands it cancels a
  pending `reboot` or `power off` confirmation and never acts.

The QEMU NVMe boot-volume smoke types `check` on the Recovery console and
requires the exact answer for its three files, including `backup.tar`,
which is too large for `show`. The host predicts the data-partition block
reads, now including a mount and every file block for `check`, so a
kernel that skipped files or wrote to the partition fails the exact count.

## Evidence

- Host: Recovery console tests for a clean volume, two failing files with
  both verdicts, one file, no files, an unknown argument, volume errors, no
  partition, and the help text. `recovery_data` tests on real WolfFS
  volumes at 512 and 4096-byte blocks: every file is read (the one too big
  for `show` included), all reads stay inside the partition and the bytes
  do not change; a flipped byte and a failed read are each reported for
  their file only, in order; missing, blank and damaged volumes are told
  apart. Six of six mutations were caught: the all-good branch, the
  verdict wording, the empty-volume branch, the Corrupt-to-verdict mapping,
  the generation, and the argument check.
- Host checker: the boot-volume validator tests catch a wrong check answer,
  a missing `check` line, a missing help line and a wrong read count.
- Emulator: the QEMU NVMe boot-volume smoke in CI, on the PR's exact head.
- Physical hardware: none.

## Not done

The console does not repair or remove a damaged file, and offers no way
to copy files off the disk. A check at boot, before Recovery is reached,
is left for later.
