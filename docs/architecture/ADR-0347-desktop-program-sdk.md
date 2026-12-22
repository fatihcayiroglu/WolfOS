# ADR-0347: A first SDK for desktop programs

## Context

The desktop programs' ABI grew over ADR-0340 to ADR-0346, but each
program spelled its system call numbers and errors as bare numbers, and
nothing described the whole ABI in one place for someone writing a
program.

## Decision

- `user/sdk/wolfos.inc` names every call number and errno value, and
  has `wolf_call` and `wolf_exit` macros. build.rs assembles every
  desktop program with `-I user/sdk`, so a program includes it with
  `.include "wolfos.inc"`.
- `reader` and `note` use it; their instructions are unchanged (the
  same numbers), which the QEMU smoke's system call counts confirm.
- `docs/sdk/README.md` gives the layout, the entry state, the call table
  and the rules (memory, files, CPU, faults), and says what is missing.

## Consequences

The ABI has one source a program can include. A C or Rust runtime
(crt0, a `wolfos` crate) is the next step; it needs a cross toolchain the
CI does not have today, so it is not started here.
