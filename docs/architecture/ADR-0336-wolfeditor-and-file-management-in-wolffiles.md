# ADR-0336: WolfEditor, file management in WolfFiles, settings in WolfFS

## Context

ADR-0335 gave the desktop WolfFiles over a WolfFS volume on a RAM disk,
able to read, delete and move files. It could not create, rename or copy
anything, and nothing on the desktop could write text: the plan named a
text editor with UTF-8, selection, a clipboard, undo, and a safe exit
when changes are unsaved, working directly with WolfFiles. WolfFS itself
stays another session's work; only its public API is used.

## Decision

- WolfFiles gains, each change in one WolfFS transaction: N makes a
  folder and F a file (an empty one, opened in WolfEditor), F2 renames,
  all three asking for a name on the last row (printable ASCII, no `/`,
  checked by WolfFS's `valid_name`); C marks a file and V writes a copy
  into the folder shown (read back with its CRC checked; folders and
  names already taken are refused; at most 8 KiB); I shows a file's size,
  blocks and CRC; S sorts by size or name; F3 filters the folder by a
  case-insensitive search, Escape clears it; E opens the selected file in
  WolfEditor. The header shows the free and total space and says RAM.
- `wolf_editor` is a pure module: an 8 KiB UTF-8 text, a 1 KiB clipboard,
  and 16 steps of undo of up to 256 bytes each. It takes the bytes the
  terminal's key encoding gives, so every keyboard layout types into it:
  printable UTF-8, Enter, Backspace, Delete, the arrows, Home and End,
  Shift for a selection, Ctrl+C/X/V, Ctrl+Z/Y, Ctrl+S to save and Escape
  to close. The cursor only stops on character boundaries. Text that is
  not UTF-8 or larger than 8 KiB is refused, never cut. It renders into
  a terminal grid with a title row (path, `*` when unsaved), the selection
  in inverse video and a note row.
- WolfEditor is the fifth desktop application (window 8, framed, 72x24,
  closed at start), in the taskbar, the launcher and Alt-Tab. Saving
  writes the whole text to its file in one WolfFS transaction; a text
  started from the launcher takes the first free `untitledN.txt` at the
  root. Escape, or the title bar's close button, with unsaved changes
  asks first and a second press closes without writing; asking for
  another file while one is unsaved leaves it open and says so. The
  desktop's keyboard layout reaches WolfEditor and WolfFiles too.
- WolfSettings writes the layout and pointer speed to `settings.conf` at
  the volume's root on every change, in one WolfFS transaction, and its
  last row says whether it was written; the desktop starts with what the
  file holds, and a `settings.conf` edited and saved in WolfEditor is
  applied. Lines it can't read change nothing; applying the file writes
  nothing back. The session prints `WOLFOS_DESKTOP_SETTINGS_SAVED`.
- WolfMonitor is sampled after every input event: besides memory and
  devices it shows the keyboard and mouse interrupts taken so far (the
  PS/2 path's own counters), the WolfFS space used of the volume's size,
  its file count and generation, and how many applications are open.
- WolfFiles, WolfEditor's window and its text are statics built at
  compile time and started or opened in place, so nothing of them passes
  through the 128 KiB boot stack; the stack-frame check stays under its
  32 KiB budget.
- The session prints `WOLFOS_DESKTOP_EDITOR_SAVED path=P bytes=N` for each
  save, before the volume's `FILES_CHANGED` line. The QEMU desktop-session
  smoke opens notes/today.txt from WolfFiles with E, types five
  characters, saves with Ctrl+S (the size checked against the seeded
  contents in the Rust source, and the transaction's new generation) and
  closes it with Escape; each of its three WolfSettings changes must be
  followed by its `SETTINGS_SAVED` line and its WolfFS transaction.

## Consequences

- The volume is still on a RAM disk: what is saved, settings included,
  lasts until a reboot, not across one.
  A persistent disk needs a block device the normal boot may use; the
  NVMe path does DMA, which stays denied in production until the IOMMU
  requirements are met, so this is separate work.
- Wide (CJK) cells and combining characters are counted as one cell each
  by the editor, as the terminal draws them today.
- Evidence is host tests and QEMU only; nothing here is validated on
  physical hardware.
