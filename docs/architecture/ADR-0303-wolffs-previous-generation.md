# ADR-0303: Read the previous WolfFS generation when the newest does not mount

Status: Accepted (draft PR; host tests only; no QEMU or physical hardware evidence)

## Context

A WolfFS change writes its new directory and contents only to blocks that
the committed generation does not use. It takes effect when a new
superblock lands in the other slot (`kernel/src/wolffs.rs`). The power-cut
tests cut every write of every kind of change, with torn writes and every
set of unflushed writes lost. In all of them the volume mounts as exactly
the old or the new state.

That covers interrupted writes. It does not cover damage that comes
later, for example:

- a directory block that rots;
- a write that the device acknowledged but never stored, behind a
  superblock it did store.

In those cases the newest superblock's own checksum still holds, so mount
takes that slot. Then the directory fails its checksum or its rules, and
mount refuses the whole volume with `Corrupt`. Recovery says the
partition is damaged and shows nothing.

Yet the other slot names the generation before. Its directory and files
sit in blocks the newest commit was not allowed to touch. Unless a later
change has started writing over them, they are still whole on disk.

## Decision

- `Volume::mount_previous` mounts the valid superblock slot that is not
  the newest, under every check `mount` makes:
  - the superblock's own checksum and geometry;
  - the directory's checksum, its block count and file count;
  - every directory rule.

  It answers:
  - `NotFound` when only one slot is valid;
  - `NotFormatted` when neither is;
  - `Corrupt` when both carry the same generation, or when the previous
    directory fails its checks.
- A volume mounted this way is read-only:
  - `is_previous()` says so.
  - Every change (`write`, `mkdir`, `remove`, `rename`) is refused with
    the new `Error::ReadOnly` before any block is written. `commit`
    refuses too.

  This matters because a commit from the previous generation would see
  the newest generation's blocks as free, write over them, and then
  write a superblock with the newest one's generation number.
- Reads and `verify` work as on any volume. A file whose blocks a later
  change has written over fails its checksum on read. It is reported as
  damaged, never returned as the previous contents.
- `mount` is unchanged. It still takes the newest valid slot, with a
  tie keeping slot 0.

## Consequences

- Recovery and tools can offer a whole, checked older state when the
  newest one is damaged. Nothing in this change calls `mount_previous`
  yet. The Recovery console's use of it, labelled as the older
  generation, is a separate change.
- The previous generation is only as fresh as the commit before the
  newest one. Anything the newest commit added is not in it. A caller
  must say which generation it shows.
- Evidence: two new host tests in `wolffs.rs`:
  - a damaged newest directory: the previous state mounts read-only,
    whole and verified, and no change is allowed;
  - a missing second slot, a blank disk, an overwritten previous
    directory, and twin generations.

  The existing 56 WolfFS tests, power cuts included, pass unchanged. No
  QEMU or hardware evidence yet.
