# ADR-0481: Reads let the desktop go on

## Context

ADR-0480 made the drivers and the queue stop waiting. WolfFS still did: a file
that was not in memory held the keyboard, the windows, sound and the network
until its last block had come. On a slow disk that is seconds.

## Decision

- **Ask before reading.** `Disk::ready` says whether a file's blocks are in
  memory. If not it sends for them and returns. Whoever asked is asked again
  once the disk has done something. WolfFS itself is as it was: when it reads,
  everything is there, so it needs no half-done states.
- **Who waits:** a program's `OPEN` and `SPAWN`, a line entered in WolfTerminal
  (`cat`, `cp`, `edit`, `open`, `run FILE.elf`, `pkg`), and in WolfFiles
  opening, editing and pasting a copy. The rest of the desktop goes on.
- **Giving up.** Ctrl-C drops the line. Any other key in WolfFiles, which says
  "Reading NAME from the disk...", takes the place of the one that waits.
- **Writes** wait the same way if the queue has no room for the whole file:
  `CLOSE` of a written file, and copies.
- **Quick disks** are waited for up to two ticks (20 ms), so nothing changes on
  them. After a disk took longer nobody waits until it is quick again.
- **Memory.** 1152 pages are kept (4.5 MiB), so that the largest file a program
  reads (4 MiB) fits. A longer one is read as before.
- `WOLFOS_DISK_QUEUE` now ends with how long the disk held the desktop, at most
  and in all, between two looks at the keyboard.

## Evidence

Host tests of each of those waits, of giving up and of files that are gone
meanwhile. `scripts/qemu_desktop_slow_read_smoke.py` holds an IDE disk to eight
reads a second: starting a program from it takes 1.8 s and holds the desktop
for 19 ms.

## Limits

- Files over 4.5 MiB, mounting, `disk install`, `disk update` and `disk check`
  still hold the desktop. ADR-0483 changes the last.
- WolfPkg's own small files beside the registry are waited for.
- QEMU's disks only.
