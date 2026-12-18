# ADR-0222: The NVMe WolfFS smoke grows a directory past 64 entries

Status: Proposed (draft PR; emulator evidence only once CI runs it;
nothing on disk changes)

## Context

ADR-0220 grew the WolfFS directory from 64 to 128 entries. A kernel from
ADR-0209 to ADR-0219 reads at most 64 entries, so the commit that first
makes the directory longer than that is preceded by a seal: the committed
state is written again, one generation on, into the other superblock slot
with `TREE` and `WIDE`. Such a kernel reads the `WIDE` slot as an
impossible directory length and skips it, so after a power cut at any
write it mounts the committed state or nothing, never an older one.

ADR-0220 tested this with host tests on an in-memory disk. The QEMU smoke
(`nvme_wolffs_smoke.rs`, `scripts/qemu_nvme_wolffs_smoke.py`) ran WolfFS on
the native NVMe driver through power cuts, but its largest directory held
five entries, so no emulated boot wrote a directory of more than one block
or a `WIDE` seal.

## Decision

The smoke gains a wide session, plan mode 3, on boots 12 to 14, run on the
volume the tree session leaves (two root files, `archive`, `archive/old`,
`archive/old/plan`):

- Change 1 makes `wide`; changes 2 to 65 write `wide/f00` to `wide/f63`
  empty, one change each. The directory ends with 70 entries in 9 blocks.
- The kernel finds how many changes the volume holds from `wide` and its
  files, which must be `f00` onwards, empty and in order, with the tree
  session's state unchanged. It prints `WOLFOS_WOLFFS_WIDE_MOUNT`,
  `WIDE_CUT` and `WIDE_OK` lines shaped like the tree session's, which it
  shares code with.
- Boot 12 cuts change 60, which adds the 65th entry, at its second write:
  the seal has landed, and the first block of the new directory is torn.
- Boot 13 makes change 60 again, this time with no seal because the
  mounted slot already carries `WIDE`, commits it and change 61, then
  loses change 62's superblock to garbage.
- Boot 14 finishes.

The validator reads the image itself after every boot. Each change takes
the lowest free entry; it predicts from the occupied entries on the image
which change grows the directory past 8 blocks and so writes the seal, and
from that every block read, written and flushed, the generation held at
the cut, the cut's result and the state on disk. A new reader mode reads
the image as a kernel from ADR-0209 to ADR-0219 would: the length word
without `TREE`, skipping a slot with `WIDE` or more than 64 entries. It
must mount the newest state or nothing, never an older one; a kernel from
before directories must mount nothing. In the planned boots it mounts the
newest state after boot 12 and nothing after boots 13 and 14.

The Python model of the kernel in `test_qemu_nvme_wolffs_smoke.py` grows
multi-block directories and the `WIDE` seal, so the validator is tested
without QEMU, including a model that never seals and one that seals again
on boot 13; both are caught.

## Evidence

- A host run of the unchanged `wolffs.rs` on a 512-byte-block disk, with
  the same five starting entries, writes for each wide change exactly
  what the validator predicts: the directory, one block more for every
  8 entries (change n writes (n + 4) // 8 + 1 blocks, so 8 from change 52
  to 59), then the superblock; change 60 writes the seal, 9 directory
  blocks and the superblock (two generations), and later changes 9 blocks.
  A mount of the result reads both slots and 9 directory blocks.
- An independent review ran the smoke's own wide and tree session code
  (copied unchanged from `nvme_wolffs_smoke.rs`) on the host against
  `wolffs.rs`, with boots 1 to 8 from the model, and every boot passed the
  validator, including a sweep of other cut points. That sweep found one
  rule too strict (a cut at change 60's superblock left only the seal,
  which a narrow kernel cannot mount); the rule is now the one above.
- `python3 scripts/test_qemu_nvme_wolffs_smoke.py`: 25 tests pass against
  the model, one of them a cut at every write of changes 59 to 61 with
  every tear.
- The QEMU evidence is the CI run of the `NVMe WolfFS power-cut smoke` step
  on this branch. This is emulator evidence only: QEMU's NVMe device keeps
  no volatile write cache, and no physical hardware was used.

## Consequences

- CI boots the smoke three more times.
- One validator check is not independent of another here: with every
  directory filled from its first entry, more than 64 entries always means
  more than 8 blocks, so the narrow reader's entry-count test never decides
  a slot on its own in this run. It is kept because the kernel it models
  has both tests.
- The Python reader still does not parse extent records (kind 2); no file
  the smoke writes needs one.
