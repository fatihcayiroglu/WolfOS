# ADR-0193: A read-only kernel window onto one page of a memory BAR

Status: Accepted (draft PR; QEMU EDU smoke; no physical hardware)

## Context

ADR-0192's register readback reads through an `MmioRead32`. Its first
QEMU stage read EDU's BAR0 through the smoke's own writable test mapping,
which is not something the supervisor could use. The kernel needs a reader
of its own that cannot write and cannot leave a mapping behind.

## Decision

`bar_window::read_u32(hhdm, entries, physical)` reads one dword. It follows
the ECAM window (ADR-0128) step for step:

- It refuses with interrupts enabled, without an uncached PAT entry, for an
  unaligned address, for a page that overlaps RAM, firmware or framebuffer
  memory in the boot memory map, for a page that already has a cacheable
  HHDM alias, and when its slot is occupied.
- It maps the page at the dedicated slot `0x0000_4000_0040_0000` as
  present, supervisor-only, read-only, NX and uncached (PCD|PWT). It checks
  the translation, reads the dword once with a volatile load, unmaps the
  page, and checks the slot is empty again. A failed unmap is `Rollback`,
  and the caller must stop.

`KernelMmioRead` implements `MmioRead32` over it. After a rollback it
refuses every later read. It counts the dwords it actually read.

The qemu-iommu-smoke readback stage now reads EDU through `KernelMmioRead`.
Its serial line says `reader=bar_window`, and the checker requires that
word.

## What this does not do

- It maps one page per read. That is slow, and fine for a readback run once
  per init or teardown step.
- It is BSP-only with interrupts off, like the ECAM window.
- There is still no production caller: no driver loads while the trusted
  key lists are empty and DMA isolation evidence denies all.

## Evidence

- Kernel warning counts unchanged (default 353, `qemu-amdvi-smoke` 289,
  `qemu-iommu-smoke` 287). `make test` rc 0.
- QEMU (`make qemu-iommu-smoke`) in CI only, emulator evidence: the
  `WOLFOS_REGISTER_READBACK ... reader=bar_window ...` line. Not physical
  hardware.
