# ADR-0228: The IOMMU smokes and the IPI smoke use the shared live mapper

Status: Proposed (draft PR; `cargo check` over every kernel feature set
and `make test` on the host; QEMU evidence from the PR's CI run only; no
physical hardware evidence)

## Context

ADR-0227 left seven files outside the graphics work that build a mapper
over the live page tables inline. Four of them print one failure line for
a bad CR3 address and another for a bad HHDM offset, and `paging::live_mapper`
returns only `None`, so moving them would have merged the two lines.
`ap_ipi_smoke` fails silently in both places, so it could already move.

## Decision

- `paging::live_mapper_checked(hhdm)` returns
  `Result<OffsetPageTable<'static>, LiveMapperError>`, with `Root` when
  `hhdm` plus the PML4 address in CR3 overflows or is not canonical and
  `Offset` when `hhdm` is not canonical. The root is checked first, as
  every caller did. It has the same safety contract as `live_mapper`, and
  `live_mapper` is now `live_mapper_checked(hhdm).ok()`.
- `amdvi_qemu_smoke::verify` and `iommu_qemu_smoke::verify` use it and
  keep their two lines unchanged.
- In the two IOMMU smokes the mapper is now built where the CR3 check
  was, before the register and EDU address checks rather than after them.
  Those checks are arithmetic on `hhdm`, so what is printed, and in what
  order, is unchanged.
- `ap_ipi_smoke::prepare_bsp` and `remap_probe_page` use `live_mapper`
  and still return `false` without a line.
- Each call has a `SAFETY:` line that says why the contract holds there.
  For `remap_probe_page` that is: the APs are running, but they touch the
  probe page only in the directed IPI handler, after an INVLPG of it, and
  no IPI is sent until the remap is published.

## Not moved

- `lapic_mmio::verify_bsp` keeps its inline mapper. The host contract test
  `test_readonly_uncached_xapic_mmio_probe` requires `Cr3::read()` and
  `OffsetPageTable::new` in `lapic_mmio.rs`. Moving the build into
  `paging` would mean changing what that test asserts, and test changes
  wait for a human reviewer's decision rather than being made to fit a
  refactor.
- `apic_timer_smoke::verify` keeps its inline mapper. With the
  `p2-ring3-timer-observe-smoke` or `p2-ring3-timer-preempt-smoke`
  feature, `run_mapped_test` calls `user_yield_switch_smoke::enter`, which
  never returns and reads the live PML4 and builds new tables while this
  mapper is still in scope. That breaks the `live_mapper` contract, so the
  call cannot carry a true `SAFETY:` line. The mapper is never used again
  on that path, but fixing the overlap is a separate change.
- `hhdm_alias_fault_smoke` and `hhdm_stack_alias` panic on a bad offset
  through `VirtAddr::new`. Moving them changes the panic text, which needs
  its own decision. `hhdm_stack_alias` also builds over a root it is
  given, not the one in CR3, with an unchecked `hhdm + root`, so it is not
  a `live_mapper` caller as written.

## Consequences

- Outside the graphics work, and besides `paging::live_mapper_checked`
  itself, four files still build a mapper inline: `apic_timer_smoke`,
  `lapic_mmio`, `hhdm_alias_fault_smoke` and `hhdm_stack_alias`.
- No failure line, success line or CI expectation changes.
