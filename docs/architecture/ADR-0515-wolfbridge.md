# ADR-0515: WolfBridge runs Windows programs

## Context

Many programs exist only for Windows. WolfOS can not contain Windows, and wants
none of its parts: it needs its own answer to what those programs call.

## Decision

- **`win PROGRAM.exe [WORDS]` is an ordinary WolfOS program.** The Windows
  program runs in its process, in Ring 3, with its rights and no more; the
  kernel knows nothing of Windows. What it breaks is its own process.
- **`user/winpe`** (pure, tested on the host) reads PE32+ files, relocations,
  imports and exports, thread storage and unwind data, and does the C library's
  `printf`, `scanf` and numbers. A page is never writable and executable: a file
  that asks for it is refused.
- **`user/win`** is Windows' libraries, in Rust on WolfOS's system calls:
  kernel32, ntdll, parts of advapi32 and bcrypt, and Microsoft's C library under
  all its names. Threads share the process's time; an exception goes through the
  program's own tables, `__try`, C++ frames that only clean up, and `longjmp`.
- **Nothing is pretended.** A function that is not there ends the program with
  its name when it is called. What there is no equivalent for is refused with
  Windows' own error.
- **`C:\` is `data/win`**, the one place it writes. A program it starts is
  another `win`, joined to it by memory they share, so standard input and output
  can be pipes. The terminal announces only the end of what the user started.
- A C library file lying beside a program is used instead of ours; one that
  calls itself kernel32 never is.
- Numbers with a point come from `libm` 0.2 (MIT, the Rust project's own).

## Evidence

- `cargo test -p wolfos-winpe`.
- `make desktop-windows-smoke`, on one processor and on two: `check.exe`, built
  for Windows from `tests/windows/check`, asks 100 questions about memory,
  threads, storage, exceptions, files, programs and pipes, libraries and C. Then
  the published Ninja 1.12.1 builds `tests/windows/hello` with the published YASM
  1.3.0 in four steps, the new `hello.exe` runs, and a second Ninja finds nothing
  to do. The published files are checked by SHA-256 and run only in WolfOS.

## Limits

- 64-bit programs only, and no .NET. Windows and the registry came with
  ADR-0518, the network with ADR-0519, C++ exceptions with ADR-0520. 32-bit
  programs are refused with that reason.
- A program that can only run at one fixed address is refused.
- 32 MiB of memory, 4 MiB per file, eight programs at once: WolfOS's limits.
- The checks were not run on Windows itself; their answers follow Microsoft's
  documentation.
