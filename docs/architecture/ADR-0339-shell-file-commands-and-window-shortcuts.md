# ADR-0339: Shell file commands, window shortcuts and a resizable WolfEditor

## Context

The desktop's terminal ran the console's fixed commands only: files were
reachable through WolfFiles and WolfEditor but not from the command line.
Windows could be closed, minimised and (WolfTerminal only) maximised with
the pointer alone. WolfEditor's window had one fixed size. A persistent
disk was looked at again: on QEMU's q35 machine and on current hardware
the disk controllers (AHCI, NVMe) move data by DMA, which stays denied in
production until the IOMMU requirements are met, and legacy PIO IDE is
not present on q35; so the volume stays on the RAM disk.

## Decision

- WolfShell gains `pwd ls cd cat mkdir touch rm mv cp edit echo`. It keeps
  a working folder (`cd`, `..` and `.` followed, `/` from the root) and
  runs the commands through a `Volume` trait, so it stays pure; the desk
  backs it with WolfFiles' new path calls (`folder`, `entry`,
  `make_folder`, `remove`, `rename`, `copy_file`), each change one WolfFS
  transaction. `cat` shows up to 768 bytes and sends larger files to
  WolfEditor; `rm` takes files and empty folders, never the root; `mv`
  and `cp` into a folder keep the name; `echo text > file` writes the text
  and a newline. `edit` opens a file, or a new name, in WolfEditor. Each
  refusal is the command's name and WolfFS's reason. WolfFiles follows
  what the shell changed (back to the root if its folder went).
- The shell's line editor counts cells with `unicode_width` (ADR-0338) and
  moves and deletes a letter with its combining marks together.
- Alt+F4 closes the focused application as its close button does
  (WolfEditor asks first with unsaved text); Left GUI+Up maximises
  WolfTerminal or WolfEditor; Left GUI+Down restores it, or minimises the
  focused application. None of them reach the window, and they do nothing
  while the launcher is open.
- WolfEditor's window is resizable like WolfTerminal's: maximise button,
  grip and restore, at most the work area, at least 20x5; its text is laid
  out again for the grid and streamed to the window, with no fixed buffer.
  Closed and launched again it is back at its first size.
- The desktop's pixel buffers and RAM disk, all zero at boot, are kept
  apart from the windows built at compile time, so they are .bss and not
  10 MB of zeros in the kernel image.
- The QEMU desktop-session smoke types `mkdir box` and
  `cp notes/today.txt box` and requires each command and its WolfFS
  transaction.

## Consequences

- Paths with spaces and quoting are not supported; names are what
  WolfFS's `valid_name` takes, without spaces between arguments.
- A persistent volume still needs a disk the normal boot may use under the
  DMA rules; that is unchanged here.
- Evidence is host tests and QEMU only; nothing here is validated on
  physical hardware.
