# ADR-0198: The HHDM aliases of the static kernel stacks are read-only

Status: Accepted (draft PR; host tests; QEMU evidence from CI only; no
physical hardware evidence)

## Context

ADR-0138, ADR-0145 and ADR-0180 put a guard page under every static kernel
stack, so an overflow through the stack's own address faults. Each of those
ADRs reports `hhdm_alias=unguarded`: Limine maps all of physical memory
writable at the HHDM, so the same stack frames stay writable through a
second address. A stray pointer into the HHDM can still overwrite a live
stack, including the saved return addresses of a CPU that is not running
the faulty code.

## Decision

- `hhdm_alias::write_protect` (pure, host-tested) makes the HHDM alias of
  each listed frame a present, read-only 4 KiB leaf. It checks every alias
  before changing anything, splits a 1 GiB leaf into 2 MiB leaves and a
  2 MiB leaf into 4 KiB leaves (each child keeps the parent leaf's flags,
  the 4 KiB children without the page-size bit), then clears the writable
  bit, then reads every alias back.
- Refused without any change: an unaligned or out-of-range frame, an alias
  outside the canonical upper half, an alias that is not mapped or maps
  another frame, and a large leaf with any bit set between bit 12 and its
  own alignment (its PAT bit or a reserved bit), so no cache attribute is
  translated. No table frame, or a readback that is not the read-only 4 KiB
  alias of the same frame, is refused too.
- `hhdm_stack_alias::protect` runs once on the BSP, IF=0, after the PMM is
  up and before PCI discovery and AP start, so no other CPU walks or caches
  the entries. It requires CR0.WP (otherwise a read-only leaf does not stop
  a supervisor write) and protects, stack by stack, the BSP stack, the BSP
  #DF IST stack and every AP slot's kernel stack and #DF IST stack: 514
  stacks, 3365 pages. Each page's frame comes from the kernel-image
  translation. Each alias is flushed with INVLPG, then CR3 is reloaded.
- These stacks live in kernel BSS for the whole boot and are never freed,
  so no alias ever needs to become writable again.
- Boot prints `WOLFOS_HHDM_STACK_ALIAS cr0_wp= stacks= read_only_pages=
  split_1g= split_2m= first_refusal=`. `scripts/smoke.py` requires
  `cr0_wp=1 stacks=514 read_only_pages=3365 ... first_refusal=none`, with
  the split counts only bounded, since they depend on how the bootloader
  built the HHDM.

Entry bits (present 0, writable 1, user 2, accessed 5, page size 7, large
PAT 12, address 12..51) come from Linux 6.12
`arch/x86/include/asm/pgtable_types.h` and QEMU 8.2.2
`target/i386/cpu.h`, recorded under `refs/`; the large-leaf PAT bit is only
in Linux, which is why such a leaf is refused rather than split.

## What this proves, and what it does not

- Proves (host): the alias of every listed frame ends as a read-only 4 KiB
  leaf for that frame, every other address translates to the same frame
  with the same writability as before, user and writable bits are never
  added, and no refusal leaves a partly changed alias set.
- Does not prove: that a write through the alias faults on real hardware.
  No smoke writes through it yet; a #PF smoke would be the next step.
- Does not cover kernel-thread stacks from the PMM-backed banks (SMP
  context, kernel threads), which are freed and reused, nor the guard
  pages' own aliases, which stay `hhdm_alias=unguarded` in their lines.
- The kernel's own page-table walk (x86_64 crate `OffsetPageTable`)
  supplies the stack frames; this ADR adds no new translation code there.

## Evidence

- Host: `kernel/src/hhdm_alias.rs` has 10 tests, run by `make test`.
  Mutations of every refusal, the present checks at each level, the
  split's flags, the parent link and the readback are caught. One mutant
  (dropping the frame's high-address check) survives because any frame
  above 2^47 already overflows an upper-half HHDM base; the check is kept.
- `scripts/test_hhdm_stack_alias_evidence.py` (6 tests) checks the boot
  line validator.
- Kernel warning counts unchanged: default 353, qemu-amdvi-smoke 289,
  qemu-iommu-smoke 287.
- QEMU: the CI `make smoke` boot line is quoted in the PR once CI has run.
- Physical hardware: none.
