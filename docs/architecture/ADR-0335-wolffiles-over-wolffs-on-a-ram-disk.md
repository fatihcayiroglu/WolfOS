# ADR-0335: WolfFiles over WolfFS on a RAM disk

## Context

WolfFS (P2) is a crash-consistent file store with host tests and a VFS
mount, but the normal kernel never used it: in the default build all of
it was dead code, about 48 of the 192 hidden compiler warnings left after
ADR-0328. The desktop had no way to look at files, and WolfFiles was on
the plan since ADR-0332. The normal boot has no block device driver yet,
and WolfFS itself is another session's work.

## Decision

- `wolf_files` is a pure module over WolfFS's public API, unchanged:
  `format`, `Volume::mount`, `mkdir`, `write`, `read`, `children`, `find`,
  `path`, `generation`, `files` and `free_blocks`.
- Its volume lives on a RAM disk (`RamDisk`, 512 blocks of 512 bytes,
  256 KiB, in the desktop session's static memory) implementing WolfFS's
  `Disk` trait with bounds checks. At desktop start it is formatted, a
  few folders and files are written, each through a WolfFS transaction,
  and the volume is mounted again, so what WolfFiles shows is what the disk
  holds. A failure leaves WolfFiles open with the reason instead.
- WolfFiles is a fourth desktop application, in a framed fixed-size
  50x16 window, closed at start: launched from its taskbar button, the
  launcher or Alt-Tab like the others. Up and Down select, Enter opens a
  folder or reads a file (WolfFS checks its CRC; a file larger than the
  1 KiB viewer is refused, never cut), Backspace closes the file or goes up
  a folder, Escape closes the file. Folders come first, then files by
  name, with sizes. Closing it brings it back at the root.
- Delete asks on its first press (the last row says what will go) and
  deletes on the second, in one WolfFS transaction (`remove`); any other
  key takes the question back; a folder must be empty. X cuts the
  selected entry and V moves it into the folder shown, keeping its name,
  in one transaction (`rename`); a folder never moves into itself. Every
  refusal is shown in words on the last row.
- The session prints one `WOLFOS_DESKTOP_FILES volume=wolffs storage=ram
  generation=G files=F free_kib=K` line before READY, and
  `WOLFOS_DESKTOP_FILE_OPENED path=P bytes=N crc=ok` for each file read.
  The QEMU desktop-session smoke opens WolfFiles from the taskbar and
  reads docs/readme.txt, its size checked against the seeded contents in
  the Rust source, then deletes hello.txt
  (`WOLFOS_DESKTOP_FILES_CHANGED files=3 generation_advanced=1`).
- The browser state and the volume (about 10 KB) live in a static, set up
  by an out-of-line function, so the boot stack keeps its budget.

## Consequences

- Nothing written to the RAM disk survives a reboot; WolfFiles says so in
  docs/readme.txt. A persistent volume needs a block device driver in the
  normal boot, which is separate work.
- Creating files and renaming in place (which needs text entry) come
  later, through the same WolfFS calls.
- WolfFS code is not changed here; the other session's ownership stands.
- Evidence is host tests and QEMU only; nothing here is validated on
  physical hardware.
