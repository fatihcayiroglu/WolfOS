# ADR-0206: WolfFS renames a file in one transaction

Status: Accepted (draft PR; host tests and a QEMU NVMe smoke; no physical hardware)

## Context

WolfFS (ADR-0205 and earlier) can create, replace and remove a file, each
as one transaction. `write` already replaces a file atomically, but only
with contents the caller holds in memory at once. The usual way to update a
file safely, used by updaters and editors, is to write the new copy under a
temporary name, check it, then rename it over the old one. WolfFS had no
rename, so a WolfUpdate or WolfRecovery step built on it could not use that
pattern.

## Decision

- `Volume::rename(dev, scratch, from, to)` gives `from` the name `to` in one
  transaction and replaces a file already called `to`.
- Only the directory changes. The renamed entry keeps its extent, size and
  CRC, so no file data is read or written. A new directory run goes to free
  blocks (never a block the committed state uses, the replaced file's
  included), then the superblock goes to the other slot, each flushed, as
  for every other change. A rename writes two blocks.
- The replaced file's blocks become free only when the rename commits. Power
  lost at any write before that leaves both names as they were.
- A rename never adds an entry, so it never grows the directory and never
  needs ADR-0205's seal. Replacing the file in the last used entry can
  shrink the directory.
- Checked before any write: a stale volume (`Remount`), the scratch size
  (`Geometry`), the new name (`BadName`) and that `from` exists (`NotFound`).
  Renaming a file to its own name succeeds and writes nothing. The last
  generation is refused by `commit` before any write, as for `remove`.
- On-disk format: unchanged. Mount already refuses two entries with one
  name, so a rename that left both names behind could not mount.

## Evidence

- Host tests (`kernel/src/wolffs.rs`, 22 tests):
  - a rename to a new, longer name writes 2 blocks and keeps the extent;
  - a rename over an existing file frees its blocks, survives a remount, and
    the freed blocks are reused;
  - refused renames write nothing and change nothing;
  - a rename over the entry that makes the directory 2 blocks long shrinks
    it to 1;
  - power cut at every write of a rename and of a rename over a file, with
    every tear and every subset of unflushed writes lost: the volume always
    mounts as exactly the old or the new state.
- Mutation check: 6 of 6 mutants killed (target not cleared, the same-name
  case checked before the lookup, no name check, name length not updated,
  directory length not recomputed, no stale check).
- QEMU smoke (`make nvme-wolffs-smoke`, emulator evidence only): the list of
  changes ends with a write of `readme.new` and a rename of it over
  `readme.txt`. The sixth boot cuts the rename's superblock (second half
  only), and the host reader requires the old state, `readme.new` still
  beside `readme.txt`. The seventh boot finishes the rename and must end
  with 3 files. The validator's own tests catch a kernel whose rename keeps
  the replaced file or copies the entry.

## Not covered

- Renames across directories: WolfFS has none yet.
- Physical hardware.
