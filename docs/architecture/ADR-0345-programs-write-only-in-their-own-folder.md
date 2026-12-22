# ADR-0345: Programs write only in their own folder

## Context

With ADR-0343 desktop programs could read the volume but not keep
anything. Letting a program write anywhere would let any program, or a
program loaded from a file, overwrite settings.conf, documents or other
programs.

## Decision

- Two more calls, answered by the desktop like the others: CREATE (24:
  name, length) starts a new version of one file and WRITE (25:
  descriptor, buffer, count) adds up to 256 bytes to it. CLOSE saves the
  whole file, at most 4 KiB, in one WolfFS transaction, so the old version
  stays until the new one is complete; a process that ends without
  closing saves nothing.
- The permission is the folder: CREATE takes a file name only, and the
  file is always `data/NAME/FILE`, where NAME is the program's name. A
  name with a folder in it, or starting with `/`, gets -EACCES; `.` and
  `..` get -EINVAL. Reads stay volume-wide. No call removes or renames.
- At most two files are being written at once, each with its own 4 KiB
  buffer in the desktop; a third CREATE gets -EMFILE.
- The desktop logs `WOLFOS_APP_SAVED pid= path= bytes=` and WolfFiles
  shows the change.
- The built-in `note` saves its arguments as data/note/note.txt, checks
  that `docs/x.txt` is refused, and prints the file back.

## Evidence

Host tests of `AppFiles` (saves only on CLOSE, the folder rule, the size
and buffer limits, a full volume, an unclosed file) and of the desk's
folder and save helpers. `make desktop-session-smoke` runs
`note hello wolf` on QEMU: one save of 11 bytes, exit 0 with the
predicted system calls, and the volume's file count one higher.
Emulator evidence only.

## Consequences

Programs cannot share files except by reading another's folder. Larger
files, appending to an existing file and a per-program grant to write
elsewhere are later work.
