# ADR-0205: A WolfFS directory may span several blocks

Status: proposed (2026-12-16)

Amended by ADR-0209: the seal is now written before the commit, not after
it, so a power cut between the two can no longer leave a pre-ADR-0205
kernel the previous state.

## Context

WolfFS v0 (`kernel/src/wolffs.rs`) kept its whole directory in one block of
64-byte entries. On the 512-byte blocks QEMU's NVMe namespace reports, and that
`recovery_data` and the `/data/` store use, that meant eight files per volume.
`MAX_FILES` was 64 only for 4096-byte blocks.

## Decision

The directory is one contiguous run of blocks. A commit writes as many blocks
as reach its last used entry, at least one and at most `MAX_FILES * 64 /
block size` (eight at 512 bytes, one at 4096). So 64 files fit at every block
size.

The superblock stores the run's length as "blocks beyond the first" in bytes
20..24, which v0 wrote as zero and required to be zero. Its consequences:

- A directory that fits one block is byte for byte the v0 layout. Existing
  volumes mount unchanged, and the host models in
  `scripts/qemu_nvme_wolffs_smoke.py` and `scripts/qemu_nvme_boot_volume_smoke.py`
  stay valid.
- A kernel from before this change skips a slot whose reserved field is
  non-zero; it never reads only the first block of a longer directory. But
  skipping is not refusing: it would mount the other slot. Right after the
  directory first grows, that slot holds the previous one-block commit, so
  the old kernel would mount a state one change old, and its next change
  would go into the slot holding the newest commit and overwrite it. An
  independent review found this, and reproduced it with the base kernel's
  `wolffs.rs` against this one.

  So the commit that takes the directory from one block to more is sealed.
  Once its superblock is written and flushed, the same superblock goes into
  the other slot, one generation on, and is flushed. That slot holds only
  the previous state, which a committed change may overwrite, exactly as the
  next change would. Both slots then name the longer directory, so an old
  kernel finds no slot it can read and refuses the volume (`NotFormatted`).
  The seal costs one superblock write and flush, and only when the
  directory grows past one block. Commits that keep it longer need no seal,
  because their other slot already holds a longer directory. A commit that
  shrinks it back to one block writes a v0 superblock, which an old kernel
  mounts as the newest state, as it should. The seal needs two generations,
  so with one left the change is refused before anything is written.

  The seal leaves one window. If power is lost after the growing commit
  lands but before the seal does, and the old kernel boots next, it mounts
  the previous state. The new kernel mounts the newest one, and its next
  change writes the other slot, which closes the window.

The directory CRC-32 now runs over every block of the run, streamed block by
block. The crash rule does not change: data and the whole new directory go to
blocks the committed state does not use, then one flush, then the
superblock in the other slot, then a flush.

Mount refuses:

- a run longer than the maximum, or running past the volume: not a
  superblock (`NotFormatted` if no other slot holds);
- a checksum that does not cover exactly the blocks read: `Corrupt`;
- a run longer or shorter than its last used entry: `Corrupt`, because a commit
  never writes one;
- any data extent overlapping any block of the run: `Corrupt`.

Allocation and the free count treat every block of the committed run as
used.

## Evidence

- Host: `make test` runs `kernel/src/wolffs.rs` as a test binary, which now
  has 18 tests. They cover the directory growing to eight blocks and 64
  files and shrinking back to the v0 bytes; a hole keeping its length;
  every refusal above; no write landing on any committed directory block;
  and a power cut, with five kinds of tear, at every write of a change that
  grows the directory from one block to two (the seal included) and of one
  that shrinks it. A model of the old kernel's slot choice mounts nothing
  after a growing change, and the newest state after a shrinking one.
- Mutation check: removing the length rule, the end-of-volume check, the
  maximum, the seal or the seal's generation check, or limiting allocation,
  overlap or the free count to the first block, or sizing by the number of
  used entries instead of the last one: each of the 9 mutations fails at
  least one test.
- Host model: `read_volume` reads multi-block directories with the same
  rules, and one new unit test exercises it.
- QEMU: the NVMe WolfFS and boot-volume smokes are unchanged and must stay
  green. They use at most eight files, so they exercise the single-block
  layout this keeps.
- Physical hardware: none.

## Not done

There are still no subdirectories and no fragmented files (a file needs one
free run). A full directory needs a second free run of its own length beside
the committed one, as a single-block directory needed one block.
