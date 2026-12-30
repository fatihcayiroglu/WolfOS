# ADR-0535: Disks with 16384 files

## Context

A WolfFS volume held 1024 entries (ADR-0440): files, folders and the records of
files in several pieces together. Every commit wrote the whole directory, and
free space, the check at mount and a new folder's number were found by comparing
each entry with every other. Raising the number alone would have made each small
save write a mebibyte and a mount take minutes.

## Decision

- The limit is 16384 entries. Up to 1024 the disk is, byte for byte, what it was,
  and older kernels go on reading it.
- Past that the directory is in pages of 4 KiB with 64 entries each. The
  superblock names a list with every page's place, checksum and number of used
  entries. A commit writes the pages it changed and the list to free blocks, then
  the superblock, so a power cut leaves the old or the new state as before. When
  the last used entry is again among the first 1024 the directory goes back into
  one piece.
- Older kernels refuse a volume in pages. Before the first commit in pages the
  committed state is sealed against them in the other superblock, as for the
  flags of ADR-0210, 0440, 0457 and 0534: they never take the older of the two
  for the newest.
- In memory the runs in use are kept sorted by where they begin, two bytes for
  each. A free run is found by going along them once. The check at mount sorts
  folders, records, names and runs instead of comparing all pairs; its rules are
  the ones it had.
- WolfFiles finds the rows of a folder anew only if the volume, the folder, the
  order or the search changed. It did so several times for each key.

## Evidence

- Host, through the kernel's own code: into pages and back at blocks of 512 and
  4096 bytes; the number of blocks a change writes; a full volume; 600 random
  changes compared with a plain list, with the sorted runs compared with the
  table after each; a power cut at every write of a commit into, within and out
  of pages; damaged pages and lists, and lists that lie with a right checksum.
  The tests from before run unchanged on the new code, but for the size the
  volume may have in memory.
- `scripts/qemu_desktop_many_files_smoke.py`: a disk with 12000 files in a folder
  is worked with, a file is opened from its window, and the power goes. The disk
  is then read whole on the host.

## Limits

- The number is fixed. A kernel holds two volumes and the rows of a listing in
  static memory, about 2.5 MiB.
- A name is still looked for from the first entry to the last used one; at 16384
  that is a mebibyte read from memory for each part of a path.
- Contents are in at most 16 pieces, as before; 64 since ADR-0557.
- QEMU only; no physical disk was measured.
