# ADR-0209: WolfFS directories and paths

Status: Proposed (draft PR; host tests only so far; no QEMU or physical hardware evidence for directories yet)

## Context

WolfFS (ADR-0205 to ADR-0208) keeps one flat list of at most 64 files. Every
name is global, and `/` is not allowed in a name. A general-purpose system
needs directories: user homes, package trees and update staging all need
names that repeat in different places. Volumes already in use must keep
working, and a kernel from before this change must never mount a volume it
would then damage.

## Decision

On disk:

- A directory is an entry like a file. Entry byte 62 is its kind (0 file,
  1 directory). Bytes 60..62 hold the id of the directory that contains the
  entry, as a little-endian u16; 0 is the root. Byte 63 stays reserved and
  must be zero. A file's bytes 60..64 at the root are therefore all zero,
  exactly as before.
- A directory entry has size, block count and CRC zero. Its `first` field
  holds its own id, 1 to 65535, unique on the volume. `mkdir` takes the
  lowest unused id.
- Bit 31 of the superblock's directory-length word (bytes 20..24) is `TREE`.
  A kernel from ADR-0205 to ADR-0208 reads that word as the directory
  length, so a slot with `TREE` looks impossible and is skipped. A kernel
  from before ADR-0205 skips any slot where the word is non-zero.
- Every committed slot whose directory holds a directory entry carries
  `TREE`. Mount refuses a directory entry under a superblock without it
  (`Corrupt`). `TREE` on a volume with no directory is the seal below, and
  mounts.
- A volume with no directories is written byte for byte as before, so
  older kernels mount it as they always did.

Rules that mount checks, besides the existing ones:

- Every parent is 0 or the id of a directory on the volume.
- No two directories share an id.
- Names are unique within a directory, not across the volume. The same name
  may appear in two directories.
- A path holds at most `MAX_DEPTH` = 8 names, the last included. Walking
  parents from any entry reaches the root within that, so a cycle is
  refused too.

The API:

- Every call that names a file now takes a path: names joined by `/`, no
  leading or trailing `/`, no empty name. Each name still follows the old
  name rules. A name with no `/` is a file at the root, as before.
- `mkdir(path)` creates an empty directory (`AlreadyExists` if the name is
  taken).
- `remove(path)` removes a file or an empty directory (`NotEmpty`
  otherwise).
- `rename(from, to)` moves a file or directory within or between
  directories. As in ADR-0206, a file replaces a file. A directory replaces
  only an empty directory, and keeps its id, so its contents move with it.
  A file never replaces a directory (`IsADirectory`), a directory never a
  file (`NotADirectory`), and a directory never moves below itself
  (`IntoItself`) or deeper than the limit allows for what is inside it
  (`TooDeep`).
- `read(path)` refuses a directory (`IsADirectory`).
- `files()` yields every file, whatever its directory, so `verify` and the
  Recovery `check` command cover them all. `children(id)` yields one
  directory's own entries. `path(entry, buf)` writes an entry's full path,
  which fits in `PATH_BYTES`.
- `/data` in the VFS lists only root-level files for now. Recovery's `list`,
  `show` and `check` use full paths, and `show` answers a directory as no
  file of that name.

Every change is still one transaction: new directory blocks to free space,
flush, then the superblock to the other slot, flush. A rename or mkdir
writes no file data.

### The seal now comes before the commit

ADR-0205 sealed the volume against a pre-ADR-0205 kernel by writing the new
superblock into the second slot after the commit landed. A power cut
between those two writes left the older slot naming the previous state,
which an older kernel would mount, so it would see a state that had already
been replaced and could later commit over the newest one.

`commit` now seals first. When the committed slot is one an older kernel
reads and the new state is one it would not read (a longer directory for a
pre-ADR-0205 kernel, or the first directory entry for a pre-ADR-0209
kernel), it writes the committed state again into the other slot, one
generation on and marked `TREE`, and flushes. Then it writes the change and
commits into the slot that held the old state. Both slots name the
committed state until the commit lands, so at every power cut an older
kernel mounts either the newest state or nothing. The write count is
unchanged: one extra superblock write. A failed seal write leaves the
volume asking to be remounted (`Remount`), with the old state in both
places.

Like ADR-0205's seal, a sealed volume makes an older kernel report it as
not formatted. A kernel that formats on that answer would lose the
volume. That is the existing trade-off and is not changed here.

## Evidence

Host tests only (`kernel/src/wolffs.rs`, 38 tests: 13 new, and 4 updated
for paths and the new seal order):

- files with one name in two directories, read by path, survive a mount;
- `path` rebuilds each entry's path and refuses a short buffer;
- `mkdir`, `remove` and every refusal write nothing; ids are reused lowest
  first;
- paths and moves stop at eight names;
- files and whole directories move between directories, with no file data
  written;
- a flat volume keeps the old bytes, and an ADR-0205 to ADR-0208 kernel
  model mounts its newest state;
- the first directory seals both slots, and removing the last one makes
  the newest slot readable to older kernels again;
- a power cut at every write, with five kinds of torn write, of: the first
  directory (from a one-block and a two-block directory), a change that
  grows the directory past one block, a file write into a directory, a
  `mkdir`, moving a directory, moving a file over another, and removing an
  empty directory. For the three sealing changes, at no cut does an
  older-kernel model mount a state other than the newest one;
- a directory entry with contents, no id, a shared id, a missing parent, a
  cycle, a duplicate name in one directory, or a bad kind or reserved byte
  is refused; a missing `TREE` bit is refused;
- `verify` names a damaged file in a subdirectory.
- Recovery (`kernel/src/recovery_data.rs`): `list` prints full paths,
  `show` takes them and refuses a directory as not found, and `check` names
  a damaged nested file by path, at 512- and 4096-byte blocks.
- Mutation check: 19 deliberate faults in the new code (seal condition,
  `TREE` rule, depth, id, name and parent rules, move and remove refusals,
  kind byte, id choice, path separator) each fail at least one test.

No QEMU run exercises directories yet, and nothing here has run on
physical hardware.

## Consequences

- Volumes with no directories stay readable by every older WolfOS kernel.
- Once a volume holds a directory, kernels from before this change refuse
  it until the last directory is removed.
- The 64-entry limit now counts directories too.
- Files are still contiguous; lifting that is separate work.
