# ADR-0238: WolfFS split files under power cuts in QEMU

Status: Proposed (draft PR; host tests against real WolfFS; QEMU evidence
from the PR's CI run only; no physical hardware evidence)

## Context

ADR-0210 lets WolfFS store a file in up to `MAX_RUNS` runs, the runs after
the first in extent records. Host tests cover it, but no QEMU boot ever
left a split file on a disk: the NVMe power-cut smoke uses a 1 MiB disk,
and its changes never fill it, so every file fits in one free run.
Filling 2047 blocks from the kernel would need far more files than the
directory's 128 entries, or a buffer of most of a megabyte. ADR-0237
taught the validator's reader to follow extent records.

## Decision

- The smoke gets a split session (plan value 4; the kernel takes it on
  boots 15 to 24, the validator runs 15 to 18) on its own blank disk of 32 blocks, a 31-block volume. Its first boot formats
  the disk. The session writes `f00` to `f22`, one block each; removes
  `f01`, `f03`, ... `f21`; then writes `split`, five blocks. No free run
  holds five blocks, so WolfFS places `split` in several runs with one
  extent record. That is 35 changes.
- The plans: a cut that lands the seal written when the directory first
  grows to a second block (change 9); a cut that lands the seal the extent
  record needs (change 35) but loses its commit; a cut at the superblock of
  change 35 once the volume is sealed, which never lands; and a boot with
  no cut, which finishes the session.
- The validator predicts each boot exactly, as for the other sessions:
  the mount line, every write of every change (data, the seal where an
  older kernel reads the committed state but would not read the new one,
  the whole directory, the superblock), the reads, writes and flushes,
  the cut, the generation and the files on the image. At the end it
  requires an extent record on the image and the same count on the
  kernel's line. A kernel from before directories, or from ADR-0209 to
  ADR-0219, must mount the newest state or nothing.
- `Volume::extent_records` gives the count the kernel prints.

## Host evidence

`scripts/wolffs_split_host.rs` runs the same session with the kernel's
own `wolffs.rs` on an image file and prints the kernel's lines. The
validator's checks pass on all four boots, reads, writes and flushes
included, and catch wrong lines and a disk left out of step; a second and third
set of plans cut a data block, a directory block and a seal that lands.
The session's constants, the file size limit and the content pattern
are checked against the kernel's text in the tests. It duplicates
the session's logic, so the QEMU run is what proves the kernel side.

## Not yet

- QEMU evidence is the PR's CI run. No physical hardware evidence.
- QEMU's NVMe device keeps no volatile write cache, so lost writes that
  completed before a flush are covered by the host tests only, as for the
  other sessions.
