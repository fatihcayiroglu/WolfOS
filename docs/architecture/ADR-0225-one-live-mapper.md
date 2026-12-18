# ADR-0225: One builder for a mapper over the live page tables

Status: Proposed (draft PR; build checks over every kernel feature set and
the existing QEMU proofs; no physical hardware evidence)

## Context

Code that maps a device register page needs an `OffsetPageTable` over the
page tables CR3 names, reached through Limine's HHDM. Eight copies of the
same function built one: `bsp_lapic_slot::mapper`,
`nvme_driver_smoke::mapper`, `ioapic_probe::live_mapper`, private copies in
`hpet_ap_timer_smoke`, `ioapic_ap_irq_smoke`, `msix_affinity_smoke` and
`xhci_smoke`, and `ap_stack::active_mapper`. `ecam_window`, `bar_window`
and `paging::mapping_roundtrip` built one inline.

All but `ap_stack::active_mapper` were safe functions that hand out a
`&'static mut` to the live PML4. Whether that is sound depends entirely on
the caller: nothing else may change or use the entries while the mapper
lives. A safe signature hid that condition. `ap_stack::active_mapper` was
an `unsafe fn` with the condition written down, but it built the HHDM
address with `VirtAddr::new`, which panics on a non-canonical offset where
every other copy returned `None`.

## Decision

- `paging::live_mapper(hhdm)` is the one shared builder. It is an
  `unsafe fn` whose contract states the condition. While the mapper lives:
  no other reference to the PML4 or a table page below it is live (no
  second mapper, inline or not, and no raw `&mut PageTable`); this CPU is
  the only one that changes the tables, and its own interrupt handlers do
  not change them either; no other CPU uses an entry while it changes or
  after it is removed without a shootdown; and CR3 does not change. `hhdm`
  is Limine's HHDM offset, which is why the lifetime is `'static`. It
  returns `None` when the PML4's HHDM address or the offset itself is not
  canonical, and never panics.
- The eight copies are removed. Every caller calls `live_mapper` inside an
  `unsafe` block with a `SAFETY:` line that says why its context meets the
  contract (BSP alone with interrupts disabled, or APs spinning without
  touching the slot it maps).
- `ecam_window`, `bar_window` and `paging::mapping_roundtrip` use it too.
  Their failure reasons stay the same (`InvalidCr3`, `invalid HHDM
  pointer`).
- `ap_stack` and `paging::mapping_roundtrip` gain the `None` result in
  place of a panic for a non-canonical offset; `ap_stack` reports it as
  its existing `GuardRefusal::BadSlot`, and `mapping_roundtrip` prints its
  existing `WOLFOS_PAGING_ERROR invalid HHDM pointer` line.
- `bar_window::read_u32` (and `KernelMmioRead`, which uses it),
  `ecam_window::with_function` and `ap_stack::install_guards` stay safe
  functions, but their docs now name the obligation they cannot check:
  the caller holds no mapper over the live tables while calling them.
- No behaviour changes on a valid boot: the same PML4, the same offset,
  the same mapper.

## Not changed

- Twenty other files still build a mapper inline. Eleven belong to the
  graphics work and stay untouched: the nine `virtio_gpu_*` files,
  `qxl_rom_live` and `hpet_clock`. The other nine are left for a change
  of their own because moving them would change what they report on a
  bad boot: `amdvi_qemu_smoke`, `apic_timer_smoke`, `iommu_qemu_smoke`
  and `lapic_mmio` print separate lines for a bad CR3 address and a bad
  offset; `ap_ipi_smoke` returns silently; `hhdm_alias_fault_smoke` and
  `hhdm_stack_alias` panic (unchecked add and `VirtAddr::new`);
  `iommu_detect` and `tpm_tis_probe` already report one combined reason
  and could move as is.
- Known, and older than this change: `iommu_qemu_smoke` keeps its own
  inline mapper live while `register_readback_stage` reads through
  `bar_window`, which builds a second one. That breaks the rule above.
  Fixing it means reordering that proof's stages or passing its mapper
  down, so it is a follow-up of its own rather than part of this move.
  ADR-0226 fixes it by passing the mapper down; the serial sequence stays
  the same.

## Consequences

- One place to audit for how the kernel reaches its live tables, and the
  exclusivity condition has to be stated in an `unsafe` block at each of
  the eighteen calls (in seventeen files) instead of being implied.
- `paging::hhdm_virtual` is now used in every build, so twelve feature
  builds lose one dead-code warning; no build gains one.
- `bsp_lapic_slot` no longer needs its `allow(dead_code)` for the
  `xhci-smoke` and `virtio-net-msix-smoke` builds, which never called its
  mapper.
