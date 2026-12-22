# ADR-0353: Desktop programs in C

## Context

Every desktop program so far was assembly (ADR-0347). The roadmap asks
for a C and Rust SDK: crt0, a linker script, ABI definitions, an
allocator, a small standard library and system call wrappers, with no
Linux or Windows runtime underneath and reproducible builds.

## Decision

- `user/sdk/c/` holds the C SDK:
  - `crt0.S` starts `main(argc, argv)` with the stack the kernel set up
    (ADR-0344) and exits with its return value;
  - `wolfos.ld` makes the same two PT_LOADs the kernel's ELF preflight
    takes (text and read-only data; data and BSS), each asserted to fit
    its page;
  - `wolfos.h` defines the ABI and wraps every call: processes, time,
    files with SEEK and LIST (ADR-0354), memory (ADR-0350), windows
    (ADR-0349) and message ports (ADR-0351);
  - `wolfos.c` has terminal output, `memset`, `memcpy`, `memcmp`,
    `strlen`, and `malloc`/`free` over MEM_MAP (small blocks from arenas
    of mapped pages, large blocks in mappings of their own, so the
    kernel's guard pages surround each arena and each large block).
- build.rs compiles C programs with the host's GCC as a freestanding
  cross compiler: `-ffreestanding -fno-builtin -mgeneral-regs-only`, no
  PIC, no stack protector, no unwind tables, `-Werror`. No floating point
  or vector registers: the kernel does not keep them for a program.
- `cinfo` (user/apps/cinfo.c) is the first C program. The desktop session
  smoke runs it.

## Consequences

C programs need no libc and no other operating system's runtime.
Segments may span pages since ADR-0355, and ADR-0356 adds a Rust
`no_std` crate over the same ABI. Floating point needs the kernel to save
the FPU and SSE state first.
