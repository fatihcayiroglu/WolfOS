# ADR-0532: Files of any size for programs

## Context

Since ADR-0440 a program reads and writes files of up to 4 MiB: each open file
lies whole in the kernel's memory. A film, a disk image or a large download
does not fit. A copy in WolfFiles took any size, but the desktop stood still
until all of it was in the disk's queue.

## Decision

- **WolfFS holds files.** A *hold* keeps the blocks of an open file from being
  given to anything else, so a program reads the file as it was when it opened
  it, even if it is replaced or removed. A *draft* is a new file's contents in
  free blocks, without a name. Giving it one is a single transaction, as for
  small files. Holds are only in memory, and the format of the disk is the same:
  if the power goes, the blocks of a draft are free.
- **Files over 1 MiB** use that. OPEN reads the file once against its checksum
  and answers only if it is whole; the desktop goes on meanwhile. READ then
  brings 64 KiB at a time from the disk. WRITE gives the volume a part each time
  1 MiB has come, and CLOSE the rest and the name. The calls are the same.
- **A draft lies in few pieces**: it takes more than it needs, twice as much
  each time, and gives back the rest. Room for the directory always stays.
- **Copies of large files** in WolfFiles and by `cp` go the same way, a part each
  time the desktop comes round. A copy nobody waits for any more is given up.
- `get` saves up to 1 GiB, and a Windows program opens files of up to 16 MiB: it
  has them in its own memory.

## Evidence

- Host tests: the power is cut at every write of a draft; a held file is read
  whole after it was removed and the disk was written over many times; a
  damaged one does not open; a full disk refuses a part and loses none; two
  drafts share a disk with small files, in 3000 changes in any order; programs that end leave nothing held.
- `make desktop-session-smoke`, storage part: a program writes 20 MiB, reads them
  back and checks them, and `cp` copies them. The desktop waited 27 ms for the
  disk at most. With one bit of it changed on the disk, neither the file nor its
  copy opens.

## Limits

- Opening a large file takes as long as reading it once, each time.
- A file that is written can't be read or changed before it is saved, and an
  existing one is only replaced whole.
- At most 64 pieces a file (ADR-0557): a disk that is full of small holes refuses a large one.
- WolfEditor, packages and programs themselves stay below 4 MiB.
- QEMU only; no physical disk was tried.
