# ADR-0541: WolfLinux runs programs built for Linux

## Context

WolfBridge (ADR-0515) runs programs for Windows. Programs for Linux on x86-64
are the other large body of software, and much of it is one file that only needs
the kernel's system calls. WolfOS is no Linux, has other system calls, and its
kernel should not learn the ones of Linux.

## Decision

- `linux PROGRAM WORDS` is an ordinary WolfOS program (`user/linux`). It loads
  the ELF file, its interpreter if it names one, or the script's, and answers
  the program's system calls itself, in ring 3, with what WolfOS gives any
  program. The kernel knows nothing of Linux.
- `syscall` is not enabled in WolfOS, so it raises #UD. The program trap
  (ADR-0514) brings that to `linux`, which does the call and goes on behind it.
- What can be decided without a machine is in `user/linuxabi`, without unsafe
  code and with host tests: ELF, the address space, paths, records, signals and
  the first stack.
- **Kernel.** `FS_BASE` (97) sets where a program's FS begins, in the lower half
  only; it belongs to the process and is switched with it, as GS is.
- **Kernel, for the two programs that load others only.** `MEM_MAP` with a third
  argument maps pages where the program says, in a low
  window from 4 MiB to 68 MiB (516 MiB since ADR-0561), as programs that cannot be moved are linked to
  4 MiB. The window counts against the same limit of 32 MiB, is never writable
  and executable at once, and nothing can be mapped below it. A program from the
  disk that is called `linux` does not get it.
- Threads, futexes, signals with their frames, faults as signals, pipes, `poll`,
  eventfd, timers, files, folders and mappings of files are there. One processor
  runs all threads of a program, one after the other.
- `/` is `data/linux/`; nothing outside can be written. `/wolfos` shows the
  whole volume to read, as any WolfOS program may. Files there get dates
  (ADR-0516).
- A system call that is not there answers ENOSYS. `--missing` lists them.

## Evidence

- Host tests of `user/linuxabi`: damaged and unusual ELF files, and the address
  space against a plain list of pages. Of the low window: its tables, limits,
  what it refuses and that every frame comes back.
- `tests/linux/check.c` asks 95 questions. `scripts/linux_programs.py` runs it on
  Linux first, so that what it expects is what Linux does.
- `scripts/qemu_desktop_linux_smoke.py`, on one processor and on two: `check` as a
  static program and with the GNU C library and its loader, ripgrep 14.1.1, fd
  10.2.0 and jq 1.7.1 as published, what they write compared byte for byte, a
  program that crashes, and a stranger called `linux`.

## Limits

- Other processes came with ADR-0542, sockets with ADR-0543,
  terminal input with ADR-0551, windows with ADR-0558.
- 32 MiB of memory and 64 MiB of addresses; more since ADR-0561. Programs linked to other places, or
  that need more, are refused or get ENOMEM.
- Every system call is a fault and costs more than on Linux.
- `/proc` has `self/exe` only. There are no users: everything belongs to 1000.
- x86-64 only; no 32-bit programs, `vsyscall` page or vDSO.
