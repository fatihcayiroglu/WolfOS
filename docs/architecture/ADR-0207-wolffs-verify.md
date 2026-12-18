# ADR-0207: Check every WolfFS file without stopping at the first bad one

Status: proposed (draft PR, awaiting human review)

## Context

WolfFS checks a file's contents against its CRC-32 only when the file is
read, and `Volume::read` needs a buffer as large as the whole file. A
recovery tool or a boot-time check that wants to know which files are
damaged had to read each one into memory, and would learn nothing about
the rest once one read failed.

## Decision

`Volume::verify(dev, scratch, bad)` reads every committed file a block at
a time into the one-block scratch buffer and checks its CRC as `read`
does. A file whose checksum does not hold is passed to `bad` with
`Error::Corrupt`, and a file with a block the device would not read is
passed with `Error::Io`. The check then moves to the next file. It
returns `Verified { files, bytes, bad }`.

- It writes nothing, flushes nothing and repairs nothing. WolfFS keeps one
  copy of each file, so nothing can be repaired, and corruption is only
  ever reported.
- Only a volume that cannot be checked at all is an `Err`: `Remount` after
  a failed superblock write, or `Geometry` for a scratch buffer of the
  wrong size.
- Bytes past a file's size in its last block are not covered by the CRC,
  which is the same rule `read` follows.
- The verdict for each file is the same verdict `read` gives.

The QEMU WolfFS smoke now calls `verify` after every mount. It requires
`verify_bad=0`, and the verified count and bytes must equal the expected
state it has just checked. The host predicts the extra block reads, so a
kernel that skipped the verify fails the exact read count.

## Evidence

- Host: 25 WolfFS unit tests, three of them new. A clean volume reads every
  file and writes nothing. Two damaged files out of four are both reported,
  in order, with the same verdicts as `read`, and a flipped byte past a
  file's size is not reported. A stale volume and a wrong scratch size are
  refused. Six of six mutations were caught: the checksum compare, the tail
  length, stopping at the first bad file, the reported error, the byte
  count, and the CRC seed.
- Host checker: the simulator catches a kernel that skips the verify and a
  kernel that reports a bad file.
- Emulator: the QEMU NVMe WolfFS smoke in CI, on the PR's exact head.
- Physical hardware: none.

## Not done

There is no recovery console command yet. The Recovery data drafts (#444)
predate multi-block directories and rename, and are left unchanged. Data
is not repaired, because there is no second copy to repair from.
