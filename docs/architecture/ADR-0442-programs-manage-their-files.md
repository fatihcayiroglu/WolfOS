# ADR-0442: Programs manage their files

## Context

A program could create files in `data/PROGRAM/` and replace them whole, but not
remove or rename one, make a folder or ask how large a file is. An editor could
not save under a temporary name first, and a game could not delete a saved game.

## Decision

- Four calls: REMOVE, RENAME, MAKE_FOLDER and FILE_INFO. The first three take
  names inside the program's own folder, `data/PROGRAM/`, by the same rules as
  CREATE; anything else is refused as it is there. FILE_INFO takes any path the
  program may read.
- Every change is one WolfFS transaction. RENAME replaces a file that has the
  new name in that transaction, so a program can write a new version beside the
  old one and swap them: after a power cut there is one or the other.
- REMOVE takes a file or an empty folder; a folder with entries is refused with
  -ENOTEMPTY. RENAME replaces only a file, by a file.
- What a program is still writing can't be removed or renamed, nor can the
  folder it is in: -EBUSY.
- A program can't remove or rename its own folder itself.
- FILE_INFO answers the size, whether the path is a folder, and whether this
  program may change it.
- C has `wolf_remove`, `wolf_rename`, `wolf_make_folder` and `wolf_file_info`;
  Rust has functions of the same names and `NewFile`, which writes a file and
  keeps it only when `save` is called.

## Evidence

Host tests cover the rules, a full volume and the mounted system files, and the
C runtime's arguments. `make desktop-session-smoke` runs `disktest names` in
QEMU on an installed disk; the log shows the six changes it makes and the
volume is checked whole after them.

## Limits

- A file is still written whole; there is no appending to one that exists.
- Files have no times.
- QEMU evidence only.
