# WolfOS SDK for desktop programs

A WolfOS desktop program is a static x86-64 ELF that WolfShell starts with
`run NAME [ARG...] [&]`, or `run FILE.elf [ARG...] [&]` from the WolfFS
volume. It runs at CPL3 in its own address space, preempted by the clock.
WolfOS has its own ABI; no Linux, Windows or BSD calls exist.

## Layout

Link with `user/hello.ld`: one text and one data PT_LOAD, one page each,
plus a stack page the kernel provides. The kernel's ELF preflight refuses
anything else. Assemble with `as --64 -I user/sdk` and link with
`ld -m elf_x86_64 -nostdlib -static -T user/hello.ld`.

## Entry

- RDI = argc (the program's name counts), RSI = argv: argc pointers to
  NUL-terminated strings, then a null pointer (ADR-0344).
- RSP is 16-byte aligned, inside the stack page. RFLAGS has IF set.

## Calls

`INT 0x80`: the number in EAX, arguments in RDI, RSI, RDX, the result in
RAX. A result from -1 to -4095 is a negative errno. All other registers
are kept. `user/sdk/wolfos.inc` names every number and error and has the
`wolf_call` and `wolf_exit` macros.

| Number | Call | Arguments | Result |
|---|---|---|---|
| 1 | WOLFOS_ID | none | the ABI id |
| 2 | U32_ADD | a, b | a + b, -EINVAL on overflow |
| 3 | EXIT_ZERO | none | does not return |
| 4 | PUTC | byte | 0; a printable ASCII byte or newline goes to WolfTerminal, any other byte -EINVAL |
| 6 | OPEN | path, length | descriptor; read-only, anywhere on the volume |
| 7 | READ | fd, buffer, count | bytes read, at most 256; 0 at the end |
| 8 | CLOSE | fd | 0; a file being written is saved now |
| 9 | EXIT_STATUS | status | does not return |
| 20 | YIELD | none | 0; gives up the rest of the slice |
| 21 | GETPID | none | the process id |
| 22 | TICKS | none | 100 Hz clock ticks |
| 23 | SLEEP | ticks, 1 to 1000 | 0 |
| 24 | CREATE | name, length | descriptor for `data/PROGRAM/name` |
| 25 | WRITE | fd, buffer, count | bytes taken, at most 256; 4 KiB a file |

## Rules a program lives by

- Memory: the kernel copies to and from a program only through its own
  page tables and frames; a bad pointer gets -EFAULT, never a fault in
  the kernel.
- Files: reads anywhere on the volume, writes only in its own folder
  `data/PROGRAM/`; `.` and `..` are refused (ADR-0343, ADR-0345).
- CPU: weighted round robin by priority, set with `nice` (ADR-0346).
- A fault at CPL3 (#DE, #UD, #GP, #PF) ends the program; WolfTerminal
  says which and where.

## Examples

`user/apps/reader.S` (prints a file) and `user/apps/note.S` (saves its
arguments) use the include. `user/apps/count.S` sleeps between lines;
`user/apps/spin.S` never makes a call and is still preempted.

Not yet: a C or Rust runtime, heap memory, more than one data page,
directory listing, sockets, windows of a program's own.
