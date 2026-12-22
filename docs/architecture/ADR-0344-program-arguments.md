# ADR-0344: Arguments for desktop programs

## Context

Desktop programs started with nothing but their entry point and an empty
stack. A program that reads files (ADR-0343) is only useful if it can be
told which one.

## Decision

- WolfShell splits `run NAME ARG...` into words (double quotes keep spaces
  in one word) and passes the arguments, each ended by a NUL, through
  `Processes::spawn` and `spawn_file`.
- `user_args::place` writes the program's name and arguments at the top of
  its stack page and, below them, an array of pointers ended by a null
  pointer. The process starts with RDI = argc (the name counts), RSI =
  argv and RSP 16-byte aligned at the array, as a C `main` expects.
- The bytes go into the stack frame the launch owns, after the audit that
  proved the page zero and before the address space is published, and the
  Ring 3 entry contract is checked with the final RSP. At most 7
  arguments and 128 bytes are taken; more is refused with `run: too many
  or too long arguments`, and nothing starts.
- `reader` prints the file its first argument names, or docs/readme.txt.

## Assertion change

A shell test listed `run hello spin` among unknown programs. It now
starts `hello` with the argument `spin`, so that line was removed from the
list of refusals; the other refusals stay.

## Evidence

Host tests of the stack layout (pointers, strings, alignment, the
untouched rest of the page, and every refusal) and of the shell's
splitting. `make desktop-session-smoke` runs `reader notes/today.txt` on
QEMU and checks its system calls match the size of that file. Emulator
evidence only.
