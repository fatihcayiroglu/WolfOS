# ADR-0545: Programs for 32-bit Windows

## Context

`win` (ADR-0515) runs programs for 64-bit Windows. Many programs exist only for
32-bit Windows, as PE32 files for x86. A processor in long mode runs their code
as it is, if a code descriptor says so, but nothing else fits: a word is four
bytes, arguments are on the stack, structures are laid out otherwise, and
exceptions go another way.

## Decision

- The Windows library is one source, `user/win`, built twice: once for x86-64 and
  once for x86. `Word` and `Long` are as wide as the program's. A function takes its
  own arguments off the stack where Windows' does, so it names all of them, also
  those it does not look at. What x86 does in its own way is in `user/win/src/short`:
  the chain of handlers at `fs:0`, C++'s `catch` in those tables, `setjmp`, thread
  variables, and the 64-bit arithmetic compilers call.
- The library for x86 is one image linked from address 0, inside the new program
  `win32`. That one is 64-bit as all programs of WolfOS are. It copies the image to
  a random place high in the low window (ADR-0515), puts its addresses right,
  protects each part as it is meant, and jumps to it in 32-bit mode. From there on
  the same system calls are made with `int 0x80`.
- The kernel has one more descriptor in its table: 32-bit code for Ring 3. Only
  programs that load those of other systems (`win`, `win32`, `linux`, `mac`) may come
  back from Ring 3 with it. In any other it ends the program, as a wrong frame does.
- The same programs may leave the processor's flag for `CPUID` turned over. Old
  programs try it to learn whether there is that instruction; it does nothing.
  The flags for single steps, I/O, alignment and interrupts are refused as before.
- Shared memory can be put where such a program says, inside the low window, so that
  a program can start others and give them their words and handles.
- `win` starts `win32` for a program that is for x86, and `win32` starts `win`: for
  what the person asked for, and waits for it, and for a program's children. Both
  have the same folder, `data/win`, as `C:`. So a `.exe` in WolfFiles, or given to
  `open`, is run by `win`, whichever kind it is.
- How large Windows' structures are is checked when the library is built, for both
  kinds of programs. One had been four bytes too long and damaged a caller.
- WolfFiles and `open` run a program for Linux or macOS too. Those have no ending, so
  the file's first bytes are looked at; what ends in `.elf` is WolfOS's own.

## Evidence

- `make desktop-windows-smoke`, on one processor and on two, for each kind of
  program: `check` in eight groups, C++'s exceptions, what is drawn through Direct3D
  11, SDL2, `gui` with keys and mouse, Notepad2 edits and saves a file, 7-Zip packs
  and unpacks. 64-bit Ninja starts 32-bit YASM four at a time and builds a program,
  which then runs. YASM 1.3.0, Notepad2-mod, 7-Zip 24.09 and SDL2 2.30.11 are the
  files their projects published for x86, pinned by SHA-256.
- `scripts/windows_sound_smoke.py` and `scripts/windows_net_smoke.py` run both kinds too:
  every sample that is heard, and streams and letters to and from the host.
- Host tests of the PE reader, the C++ tables, the heap in the low window, shared
  memory at a given place, and the flags.

## Limits

- `win` waiting for `win32` is one more process of the eight there can be.
- x86 only up to what `win` can do (ADR-0515 to ADR-0538). There is no 16-bit code, no
  `int 0x2e`, and no segment but `fs` that a program could set up.
- A program sees one processor architecture, x86. `IsWow64Process` says that it runs
  on a 64-bit system.
- The window from 4 MB to 68 MB is all the address space a program has, less the
  library's part.
- No file of a 32-bit Windows was looked at; what is expected is what is published.
- QEMU evidence.
