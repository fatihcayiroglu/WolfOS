# ADR-0220: WolfFS directories grow to 128 entries, sealed against older kernels

Status: Proposed (draft PR; host tests only; QEMU does not reach a wide
directory; no physical hardware)

## Context

A WolfFS volume (ADR-0205 to ADR-0219) holds at most 64 directory entries:
one 4096-byte block, or eight 512-byte blocks. Files, directories
(ADR-0209) and extent records (ADR-0210) all take entries, so a volume with
a few nested directories and split files runs out well before 64 files.
Directory scalability is on the P3 list.

ADR-0219 halved the memory an entry costs in memory, so a `Volume` went
from 7,736 to 4,152 bytes. That leaves room to double the directory and
stay near the size a volume had before ADR-0219.

The hard part is older kernels. A kernel from ADR-0209 to ADR-0219 masks
`TREE` off the directory-length word (one from ADR-0205 to ADR-0208 reads
the whole word as the length) and accepts a span of at most eight
blocks at 512 bytes, or one at 4096 bytes, and at most 64 files. It skips a
slot that names more of either, falls back to the other slot, which holds
the previous generation, and mounts that older state as if it were
current. A write on
that kernel would then lose every change since.

ADR-0205 and ADR-0209 met the same problem (longer directories, then
directories and extent records) with a seal: before the first commit an
older kernel cannot read, the committed state is written again one
generation on, marked so that kernel skips it, into the other slot. The
older kernel then finds no slot it can read and refuses the volume.

## Decision

- `MAX_FILES` is 128 at every block size: two 4096-byte blocks or sixteen
  512-byte blocks. `NARROW_FILES` (64) names what the older kernels read.
- The directory-length word gains `WIDE`, bit 30, beside `TREE`, bit 31.
  This kernel masks both off to get the span. An ADR-0209 to ADR-0219
  kernel masks only `TREE`, so a slot with `WIDE` names a span of more than
  a billion blocks to it, which it refuses. Kernels from before ADR-0209
  already skip any slot with `TREE`.
- A commit is sealed when the committed state is one a narrow kernel reads
  (no `WIDE`, a span within the narrow limit) and the new directory's span
  is past the narrow limit. The span runs to the highest used entry, as
  ADR-0205 set it. The seal is the committed state written one generation
  on with `TREE` and `WIDE` into the other slot; then the new state is
  committed, without `WIDE`, into the old slot. Once the committed span is
  past the narrow limit no further seal is needed: a narrow kernel already
  cannot read it. A commit whose span is back within the first 64 entries
  is written plainly and is narrow-readable again; growing past them once
  more seals again.
- The directory is not compacted, so removing files does not by itself
  bring the span back: 65 files with the first two removed leave 63 files
  whose span still reaches entry 65, and an older kernel still refuses the
  volume. That is safe, but going back to an older kernel needs the
  entries past 64 removed, not just any files.
- The new state is committed without `WIDE`. Only the seal carries it, so
  the bit says "this slot exists to stop a narrow kernel", the way `TREE`
  says it for pre-ADR-0209 kernels. A narrow kernel still cannot read the
  new state, because its span or its file count is past its limit.
- The ADR-0209 seal is unchanged. When both apply in one commit, one seal
  carries both bits.
- A volume mounted from its seal (power cut after the seal, before the
  commit) has `wide` set; the next growth is not sealed twice, and a
  change that leaves it at 64 or fewer entries commits without `WIDE`.

On disk nothing changes for a directory of 64 or fewer entries: every such
commit is byte for byte what ADR-0219 writes.

A `Volume` is now 8,248 bytes, about the 7,736 it had before ADR-0219.
The stack frames grow with it. Measured on the host at the kernel's release
settings (opt-level "s", LTO, one codegen unit), `Volume::write` goes from 12,776 to
25,064 bytes (it holds three copies of the directory), `Volume::mount` from
8,552 to 16,744, and `remove` and `mkdir` from 4,360 to 8,456. Today these
run only on the 128 KiB boot stack, which has a guard page, so an overflow
would stop the kernel rather than corrupt memory. The 16 KiB user-entry
stack could not hold `Volume::write`, and a 32 KiB application-processor
stack would hold it with little room to spare. Before `/data` writes reach
a system call or another CPU, the copies in `write` have to be cut or that
path given a larger stack.

## Testing

Host tests in `kernel/src/wolffs.rs` (54, all pass) and the full
`make test`. The emulations of older kernels were made faithful to what
those kernels read: the ADR-0205 to ADR-0208 and ADR-0209 to ADR-0219
readers refuse a slot with `WIDE` or more than 64 files, and the v0 reader
takes only a one-block directory, as before. A test that only passed
because the emulation read the new layout would now fail.

- Growing to exactly 64 entries is not sealed (9 device writes); the 65th
  entry is (11 writes, the seal first and the commit last). The seal word
  carries `TREE` and `WIDE`; narrow, pre-ADR-0209 and v0 readers all refuse
  the volume; this kernel mounts 65 files. The next growth takes 10 writes.
  Shrinking back is narrow-readable; growing again seals again. The same
  holds for a tree volume and for 4096-byte blocks (65 entries take two
  blocks, and narrow readers refuse it). At 1024 and 2048 bytes the
  narrow limit is four and two blocks, and the first wide commit seals.
- A power cut at every one of the 11 writes of the first wide commit leaves
  a volume this kernel mounts as either the old or the new state, and that
  a narrow kernel, and a kernel from before ADR-0209, either mounts as the
  old state or refuses, never mounts as an older one.
- A volume mounted from its seal is not sealed twice, and a remove from it
  commits a narrow-readable state.
- Mutation testing of the new commit rule: 13 mutants, 12 killed by the
  tests. The survivor drops `count <= narrow` from the test for whether a
  narrow kernel reads the new state. It is equivalent: whenever that clause
  is false, `wide` is true and seals the commit anyway. The clause is kept
  because it states what a narrow kernel reads.
- `scripts/qemu_nvme_wolffs_smoke.py` reads 128 entries, masks `WIDE`, and
  its `older=True` reader refuses a slot with `WIDE` or more than 64 files.
  A new validator test checks both.

The NVMe WolfFS QEMU smoke still writes a handful of files, so it proves
this kernel's 64-or-fewer path is unchanged in QEMU, not a wide directory.
No physical hardware was used.

## Alternatives

- A new magic (`WOLFFS02`) for wide volumes: older kernels would refuse
  them outright, but so would they refuse a wide volume shrunk back to 64
  entries, and the volume would need a format step to upgrade.
- Growing to 256 entries at once: 16 KiB per copy on the kernel stack.
  128 keeps the volume at its pre-ADR-0219 size; a later step can go
  further once a change no longer copies the whole directory.
