# ADR-0237: The WolfFS QEMU validator reads extent records

Status: Proposed (draft PR; host tests only; no QEMU or physical hardware
evidence for split files yet)

## Context

Since ADR-0210 a file that does not fit in one free run is stored in up to
`MAX_RUNS` runs: the first in its entry, the rest in extent records,
directory entries of kind 2. The NVMe power-cut validator,
`scripts/qemu_nvme_wolffs_smoke.py`, has its own reader of the disk image,
and that reader refused any entry of kind 2 as corrupt. So a QEMU run that
leaves a split file on the disk could not be checked at all, and no QEMU
evidence for split files exists. This is the first step towards it.

## Decision

`read_tree` follows extent records with the rules the kernel applies in
`Entry::decode` and `Volume::consistent`:

- A record is kind 2: the owner's entry index in bytes 0 and 1, bytes 2 to 7
  and 56 to 61 zero, byte 63 zero, then three (first, count) runs from byte
  8. The first run is not zero, a zero run is all zero, and only zero runs
  follow it.
- A record's owner is a file whose entry holds a run of its own; records
  may stand anywhere in the directory, before their file too.
- A file whose entry holds no run has 0 as its first block (the kernel's
  rule, which this reader did not check before) and, since its runs add
  up to nothing, size 0.
- A file has at most `MAX_RECORDS` (5) records, all full but the last, and
  its runs, its own first then its records' in directory order, add up to
  the blocks its size needs. Each run starts at block 2 or later, ends
  inside the volume, and overlaps no other run, the directory or the
  superblock slot read.
- The contents checksum is over the runs in that order.
- Records count in the superblock's entry count and need the `TREE` bit, as
  directories do.

A reader for kernels from before ADR-0209 still refuses records: such a
volume has `TREE`, and that reader skips any superblock with it. The
`narrow` reader, for kernels from ADR-0209 to ADR-0219, now reads them, as
the kernels from ADR-0210 on do; the ADR-0209 kernel alone refused them.

## Evidence

- Ten new host tests in `scripts/test_qemu_nvme_wolffs_smoke.py`. Every
  bad volume in them is otherwise whole, so only the check it is about can
  refuse it, and each asserts the reason given. Every data block holds
  different bytes, so the tests see the order of the runs.
- All 21 mutants of the new checks (each check removed or weakened, and
  the runs read in another order) are caught by the tests.
- A 2047-block volume written by the kernel's own `wolffs.rs` (100 small
  files, every other one removed, then a 10-block file in a directory and a
  40-block file in the holes, five extent records in all) is read back by
  the new reader with every file's contents matching. The reader on `main`
  refuses it. The program that wrote it is not committed: it is a host
  build of `wolffs.rs` with an in-memory disk.

## Not yet

- No QEMU boot yet leaves a split file on the disk. The smoke's 1 MiB disk
  never fragments under its fixed list of changes, so that needs either a
  change list that makes holes first or a prepared image. That is the next
  step, and only CI can give its QEMU evidence.
- No physical hardware evidence.
