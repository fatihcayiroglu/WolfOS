# ADR-0356: Desktop programs in Rust

## Context

ADR-0353 gave desktop programs a C SDK and named a Rust `no_std` runtime
over the same ABI as the next step. WolfOS must not depend on another
operating system's runtime, so the Rust standard library is out.

## Decision

- `user/sdk/rust/wolfos.rs` is a `no_std` library crate, `wolfos`, built
  by build.rs as an rlib for `x86_64-unknown-none` with `-D warnings`,
  the small code model, static relocation and `panic=abort`.
- It wraps every call the C SDK does: the terminal with `print!` and
  `println!` over `core::fmt`, files that close on drop and SEEK, folder
  listings, heap pages, windows that are destroyed on drop, their events,
  and a WolfGFX list builder.
- `entry!(main)` gives a program its `_start` in `.text.start` (where the
  linker script puts the entry), turns argc and argv into `Args`, exits
  with `main`'s result, and installs a panic handler that prints the
  message and exits 101.
- Programs link with the C SDK's `wolfos.ld`, so the kernel loads both
  the same way (ADR-0355). The target uses no floating point or vector
  registers, which the kernel does not save for a program.
- `rinfo` (user/apps/rinfo.rs) is the first Rust program; the desktop
  smoke runs it.

## Consequences

Rust programs build with the toolchain the kernel uses and no custom
target file or `build-std`. A custom target specification, an allocator
behind `alloc`, and floating point (after the kernel saves FPU and SSE
state) are later steps.
