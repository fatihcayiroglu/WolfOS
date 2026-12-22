# ADR-0343: File calls for desktop programs, answered by the desktop

## Context

Desktop programs (ADR-0340, ADR-0341) could only print, sleep, yield and
exit. To be real applications they must read their own data. The kernel
already had a checked user-copy walk (`user_copy`) and a draft of the
OPEN/READ/CLOSE register convention (`user_file_io`), but both were
only built into acceptance smokes, and WolfFS lives inside the desktop,
which owns it while a program runs.

## Decision

- A program calls OPEN (6: path address, length), READ (7: descriptor,
  buffer address, count) and CLOSE (8: descriptor) with INT 0x80, the
  convention `user_file_io` documented. The trap does not touch the file
  system: it saves the program's registers, registers them as a saved
  context with the address-space owner and ends the slice with the call
  pending. A process with a pending call is never scheduled.
- Between slices the desktop takes each pending call (`user_app::request`),
  answers it through `app_files::AppFiles` against WolfFiles' volume, and
  writes the result into the saved RAX (`user_app::answer`). The program
  resumes through the usual saved-context path. The desktop is the only
  code that ever holds WolfFS, so no second reference to it exists.
- The program's memory is read and written only by `user_copy`'s page
  walk, which requires PRESENT and USER at every level (and WRITABLE for
  writes), reached through the HHDM and only inside the process's own
  leased frames: its four page tables for the walk and its text, data
  and stack pages for the bytes. A pointer outside them, into the kernel
  half or into a read-only page gets -EFAULT; nothing is written unless
  every byte checks.
- Programs may only read. Paths are relative to the volume's root; empty,
  `.` and `..` parts are refused, so a path cannot leave the volume.
  A read returns at most 256 bytes. Descriptors carry a slot and a
  generation and belong to one process: another process's descriptor, or
  a closed one whose slot was reused, gets -EBADF. Eight files may be open
  in all; whatever a process leaves open is closed when it ends.
- The built-in program `reader` exercises it: it prints docs/readme.txt
  64 bytes at a time, then checks that `../hello.txt` gets -EINVAL and a
  read into kernel memory gets -EFAULT, and exits with one file open.

## Evidence

- Host tests of `AppFiles`: reads to the end in pieces, the 256-byte cap,
  refused paths and pointers (nothing moves on a refused read), and
  descriptors bound to one process and one open.
- `make desktop-session-smoke` runs `reader` on QEMU: exit 0 with exactly
  the system calls the file's size predicts, and its open file closed for
  it before its exit is reported. Emulator evidence only.

## Consequences

- A file call costs a slice: fine for documents and settings, not for
  bulk data. Writes, directory listing and larger reads are next, under
  the same request model, which is also the path for IPC with the
  desktop.
- `user_copy` is now built into the desktop.
