# ADR-0440: Larger files and longer folders

## Context

A program could read or write a file of at most 32 KiB, held whole in kernel
memory, and a WolfFS volume held at most 128 files and folders. A sound, a
picture or a folder of notes did not fit.

## Decision

- A program's file may be 4 MiB. An open file's bytes are kept in 4 KiB pieces
  from one pool of 8 MiB, taken as the file grows; when none is left the write
  fails with -ENOMEM and the file stays as it was. One call moves up to 4 KiB.
- The desktop's and Recovery's volumes hold 1024 files and folders. A volume is
  marked by a superblock bit in its first commit past 128 entries. A kernel
  from before this change does not know the bit and refuses the volume rather
  than read half of its directory; a volume that stays shorter is unchanged.
- A change to the directory no longer works on a second copy of it. The few
  entries a change touches are kept, and put back if the commit fails.
- Copying a file is one checked WolfFS transaction of any size, block by block.
- The RAM disk is 4 MiB. A package may hold a program of 1 MiB.
- Copies between the desktop and a program walk the page tables once a page
  instead of once a byte. All of a range is found before any of it is copied.
  Interrupts are held off for one copy at a time, not for a whole file call.
- `play` reads a WAV file piece by piece.

## Evidence

Host tests cut the power at every write of the first commit past 128 entries
and of a large copy, fill a volume to 1024 entries, fail a change and compare
the directory, and read a volume of 200 files through Recovery.
`make desktop-session-smoke` runs `disktest` in QEMU on an installed disk: a
4 MiB file and 200 small ones are written and read back byte by byte, copied and
checked, and found whole on the next start from the disk alone.

## Limits

- A file is written to the volume when it is closed, not before, and the whole
  desktop waits for that. On the emulated IDE disk 4 MiB take seconds.
- The size of one file is bounded by the pool, not by the disk.
- QEMU evidence only.
