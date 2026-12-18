# ADR-0226: The IOMMU QEMU proof reads its BAR through the mapper it holds

Status: Proposed (draft PR; `cargo check` over every kernel feature set
and `make test` on the host; QEMU evidence from the PR's CI run only; no
physical hardware evidence)

## Context

ADR-0225 made `paging::live_mapper` an `unsafe fn` whose contract forbids
a second live reference to the page tables. It also recorded an older
break of that rule: `iommu_qemu_smoke::verify` builds its own mapper over
the live tables, maps the IOMMU and EDU register pages, and while that
mapper is still live (it unmaps both pages with it afterwards) runs
`register_readback_stage`. That stage reads EDU's BAR0 through
`bar_window::KernelMmioRead`, and every read built a second mapper with
`live_mapper`. Two `&mut` to the same PML4 at once is undefined behaviour
in Rust, whatever the hardware does.

## Decision

- `bar_window` splits its read into the refusals that come before any
  page-table access (`check`) and the map, read and unmap (`read_mapped`).
  `read_u32` is `check`, `live_mapper`, `read_mapped`, in that order, as
  before. The new `read_u32_through` is `check` and `read_mapped` with a
  mapper the caller already holds; it takes the HHDM offset for its alias
  checks from that mapper, so the two cannot disagree.
- `KernelMmioRead::through(mapper, hhdm, entries)` builds a reader that
  reads through the caller's mapper (held in a `RefCell`, since
  `MmioRead32::read_u32` takes `&self`). `KernelMmioRead::new` and
  `read_u32` are unchanged; after this change no kernel code calls them
  (the proof was their only caller), and they stay for a caller that
  holds no mapper.
- `register_readback_stage` takes `verify`'s mapper and uses
  `KernelMmioRead::through`. Nothing else in the proof changes: same
  stages, same order, same serial lines.

## Consequences

- No call in the kernel now holds two mappers over the live tables at
  once through `bar_window`.
- The refusals and their order are the same on both paths, except that
  `read_u32_through` cannot report `InvalidCr3`: the caller's mapper was
  already built.
- Other inline mapper builders named in ADR-0225 are unchanged.
