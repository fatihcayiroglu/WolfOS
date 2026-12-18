# ADR-0221: WolfFS mount and write hold one copy of the directory

Status: Proposed (draft PR; host tests only; nothing on disk changes)

## Context

ADR-0220 doubled the directory to 128 entries, so each copy of it in memory
is 8 KiB. The kernel has no heap, and `Volume::write` held three copies on
the stack: the working copy, a second one for the placement it tried, and
the result moved into a third slot before the commit. `Volume::mount`
built the directory in its own frame and returned the volume by value, so
the caller held a second copy until it moved the volume into its mount
table. ADR-0220 recorded that `write` then needed more than the 16 KiB
user-entry stack holds, so it could not run on a system-call path.

## Decision

- `write` keeps one working copy. When the directory does not fit after
  the first placement, the second placement takes the first one's extent
  records out again with `clear_records`, then puts the file in its new
  runs, instead of starting again from a second copy. The base already had
  `index`'s old records cleared, so the only records `clear_records` takes
  out are the ones the first placement made; their slots go back to all
  zero bytes, as they were. `put_file` fills the first free slots, so the
  second placement picks the same slots and writes the same bytes it would
  have written into a fresh copy.
- `Volume::mount_into(&mut Option<Volume>, ..)` mounts into storage the
  caller already holds, such as a mount table: the volume is put in place
  first and the directory is read straight into it. On any error the
  storage is left `None`. `Volume::mount` is `mount_into` on a local and
  still returns the volume by value. The `/data` mount and remount in
  `vfs_data` use `mount_into` on their mount table.
- Nothing on disk changes, and every error is returned in the same order
  as before.

## Evidence

- WolfFS host tests: 56 pass, two of them new.
  - `a_second_placement_in_the_same_copy_matches_a_fresh_copy` places a
    file twice in one copy, with `clear_records` between, and once in a
    fresh copy, for 20,000 random tables between 90 and 100 percent full,
    random indexes, new or replaced files and 0 to `MAX_RUNS` runs each
    time. Results and tables match, including over 1,000 cases where the
    second placement needs fewer records and some where it fails with
    `DirectoryFull`; the test checks it reached both.
  - `mount_into_holds_a_volume_only_when_the_mount_succeeds`.
  - Taking `clear_records` out of the second placement in `write` fails
    four older tests: a split file leaving room for its directory, a file
    in too many runs refused, records past the last file, and a power cut
    through a split file.
- vfs_data host tests pass, and `make test` passes (see the PR).
- A differential run against the ADR-0220 code (a6d3ea8): 96,000 random
  writes, mkdirs, renames and removes at 512, 1024, 2048 and 4096-byte
  blocks on volumes of 40, 80 and 300 blocks, up to 100 entries. Every
  result, every byte of the disk, and the result and generation of a
  remount after each operation matched. About a thousand writes in that run
  reached the changed lines of the second placement.
- Peak stack, measured on the host (x86_64 Linux, not the kernel's
  `x86_64-unknown-none` target) with opt-level "s", LTO, one codegen unit
  and `panic = "abort"`. Each operation runs in its own non-inlined
  function on a thread with the smallest stack it completes on, above a
  fixed 64 KiB pad, minus an empty operation on the same pad. Mount counts
  the caller keeping the volume. The volume has a directory, 90 files and
  30 removed; the "second placement" row is a 120-block volume with 80
  one-block files, every other one removed, and a 10,000-byte write that
  splits and takes the second placement.

  | Operation | ADR-0220 (bytes) | This change (bytes) |
  |---|---|---|
  | `mount`, volume kept by the caller | 25,792 | 1,147 (`mount_into`) |
  | `write`, 9,000 bytes | 25,854 | 9,533 |
  | `write`, second placement | 25,916 | 9,595 |
  | `remove`, `mkdir` | 8,773 | 8,773 |

  These differ from the frame sizes ADR-0220 records, because those count
  one function's frame and these count the deepest point of the whole
  call. `write` now needs about 9.4 KiB, leaving about 6.6 KiB of the
  16 KiB user-entry stack for the system-call path around it. That margin
  is not measured in the kernel; before `/data` writes reach a system call,
  it should be. A caller that uses `mount` rather than `mount_into` still
  holds a second 8 KiB copy.
- QEMU: the NVMe WolfFS smoke in the PR's exact-head CI. No physical
  hardware was used.

## Alternatives

- A static working copy: no stack at all, but it would need a lock once
  more than one CPU writes.
- Editing the committed table in place and undoing on failure: a power cut
  or an I/O error would leave memory disagreeing with disk until the undo
  ran.
