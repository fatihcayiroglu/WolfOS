# ADR-0210: WolfFS files in more than one run of blocks

Status: Proposed (draft PR; host tests only; no QEMU or physical hardware evidence for split files yet)

## Context

Until now a WolfFS file (ADR-0205 to ADR-0209) had to fit one free run of
blocks. A volume that has seen files written, replaced and removed ends up
with its free space in holes, and a write could fail with `NoSpace` while
most of the volume was free. WolfFS has no allocation map: the committed
directory alone says which blocks are in use, and that is what keeps every
change crash-consistent with no extra structure to keep in step. Any
answer has to keep that.

## Decision

On disk:

- A file's entry still names its first run in `first` and `count`.
- Entry kind 2 (byte 62) is an extent record. It has no name. Bytes 0..2
  hold the index of the file's entry in the directory, as a little-endian
  u16; bytes 8..56 hold up to three more runs of that file, each a
  little-endian `(first block, block count)` pair of u64s. Bytes 2..8,
  56..62 and 63 are zero. The first run of a record is never empty, an
  empty run is all zero, and only empty runs follow it.
- A file's runs, in order, are its own and then those of its records in the
  order the records stand in the directory. All but the file's last record
  are full. A file has at most five records (`MAX_RECORDS`), so at most 16
  runs (`MAX_RUNS`).
- A record counts as a used entry: in the superblock's entry count, in how
  many directory blocks a commit writes, and in the 64-entry limit.
- A volume holding a record carries `TREE` in its superblock, as one holding
  a directory does (ADR-0209). A kernel from ADR-0205 to ADR-0208 would read
  a record as a file, so the first record seals the volume before it
  commits, exactly as the first directory does.
- A kernel from ADR-0209 refuses kind 2 as `Corrupt` and mounts nothing. It
  never mounts an older state: it reads only the newest slot.
- A file that fits one free run is placed exactly as before, with no
  record, so volumes that never need a split file keep their bytes.

Rules that mount checks, besides the existing ones:

- Every record's owner is a file with contents: not a free slot, another
  record, a directory or an empty file.
- A file's runs add up to the blocks its size needs, it has at most five
  records, and every record but its last is full.
- Every run lies in the data area, clear of the slots and the directory, and
  no block belongs to two runs.
- A record under a superblock without `TREE` is `Corrupt`.

Placement:

- `write` first looks for one free run, lowest first, as before.
- If none holds the file, it takes the longest free runs, the lowest of
  equals, each whole but the last, which takes only what is left. More than
  16 runs is `TooFragmented`; fewer free blocks than the file needs is
  `NoSpace`. Neither writes anything.
- The new directory must still find a run clear of the new file. If the
  runs took the room it needed, `write` keeps the lowest run that holds the
  directory first and places the file around it.
- Records go in the lowest free entry slots. `remove`, a `write` that
  replaces a file and a `rename` that replaces one free its records with
  it. A `rename` moves only the entry, so its records still name it.

A change is still one transaction: data to free blocks, flush, the new
directory with its records to free blocks, flush, then the superblock. A
replaced or removed split file's blocks stay committed until the change
commits.

## Evidence

Host tests (`kernel/src/wolffs.rs`, 48 tests, 10 new):

- a file no single run holds goes in the longest free runs, in order, with
  the rest in records; it reads back before and after a mount, and `verify`
  passes; a file one run holds still takes one run and no record;
- a volume with no split file keeps its blocks and bytes and is not sealed;
- records go with their file when it is replaced, replaced by a rename or
  removed, and stay when it moves into a directory; with no record or
  directory left, older kernels can read the volume again;
- with one-block holes, files grow to exactly 16 runs, then the next block
  is `TooFragmented` and nothing is written;
- a split file keeps room for its directory where taking the longest runs
  would leave none; more than the free blocks is `NoSpace`;
- a power cut at every write, with five kinds of torn write, of the first
  split file on a flat volume (an older-kernel model mounts the newest
  state or nothing at every cut), and of a split file written, replaced,
  replaced by a rename, moved and removed on a sealed volume;
- records whose owner cannot have one, runs over another file, the
  directory, the slots or the end of the volume, runs that do not add up,
  a sixth record, a short record before the last, and each byte rule are
  refused as `Corrupt`; so is a record without `TREE`;
- records that start a new directory block are written and read;
- `verify` and `read` find damage in a block of a later run.

Mutation check: 28 deliberate faults in the new code (kind byte, byte
rules, entry counting, sealing, every mount rule, freeing records,
placement order, the run limit, keeping room for the directory, reading
runs in order) each fail at least one test.

No QEMU run splits a file yet, and nothing here has run on physical
hardware.

## Consequences

- A volume with free space in holes can take files up to the free space,
  as long as it lies in 16 runs or fewer.
- Placement is still a scan of the volume against the committed directory,
  now repeated once per run. That is fine for the volumes in use today and
  is the cost of having no allocation map.
- Each record takes one of the 64 directory entries, so a volume full of
  split files holds fewer of them.
- A kernel from before this change refuses a volume with a split file
  instead of misreading it.
