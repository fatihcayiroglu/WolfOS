# ADR-0138: Guard pages under every AP kernel stack

## Status

Accepted. The guard installation and its page-table readback run on
every boot; the four-vCPU topology smoke (QEMU TCG) requires all three AP
slots guarded. Emulator validation only, not physical hardware. A
deliberate overflow that the CPU faults on is not part of this change.

## Context

Each secondary CPU switches to a 32 KiB stack in kernel BSS
(`ap_stack.rs`). The stacks sat next to each other with only a canary
at the bottom, so an overflow on one AP wrote silently into the stack of
the slot below it; the canary is checked only once, at entry. The
existing guarded-stack code (`kernel_stack_guard`, `high_half_stack_arena`)
builds its own tables in reserved slots and is used only by smoke
features; no CPU runs on it.

## Decision

- Each slot is now `#[repr(C, align(4096))] { guard: [u8; 4096],
  stack: [u8; 32 KiB] }`. Compile-time asserts pin the layout.
- `ap_stack::install_guards` runs on the BSP after every canary is
  written and before any AP is started. For each AP slot it checks the
  guard page is mapped, removes its 4 KiB leaf from the active kernel
  page tables (`OffsetPageTable::unmap`, then `invlpg`), and reads back
  that the guard no longer translates while the stack's first and last
  pages still do.
- A guard inside a 2 MiB or 1 GiB leaf is refused (`huge_leaf`), not
  split; any readback surprise is refused (`readback`). A refused slot
  keeps its canary only, and the boot line says so:
  `WOLFOS_AP_STACK_GUARD slots=N guarded=N refused=0 first_refusal=none guard_kib=4 hhdm_alias=unguarded`.
- The bootloader's HHDM alias of the same physical frames stays mapped
  and writable, and the line states it. Only the address the AP uses as
  RSP is guarded.
- An overflow now raises #PF on the guard; the push of the fault frame
  fails, so the CPU takes #DF on the AP's own IST stack (already
  per-AP in `interrupts.rs`), whose handler halts that CPU.

## Consequences

- An AP stack overflow can no longer corrupt the neighbouring AP's
  stack through the kernel-image mapping.
- The BSP's Limine stack is not covered.
- Still open: a QEMU smoke where an AP really overflows and the BSP
  observes the #DF, and physical-hardware validation.
