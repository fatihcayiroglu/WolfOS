# ADR-0227: IOMMU detection and the TPM probe use the shared live mapper

Status: Proposed (draft PR; `cargo check` over every kernel feature set
and `make test` on the host; QEMU evidence from the PR's CI run only; no
physical hardware evidence)

## Context

ADR-0225 left nine files building a mapper over the live page tables
inline, because moving them could change what they report on a bad boot.
Two of them already report one combined reason for a bad CR3 address or
a bad HHDM offset, so they can move without that change:
`iommu_detect::detect` prints `WOLFOS_IOMMU_DETECT_ERROR
invalid_cr3_or_hhdm`, and `tpm_tis_probe::with_locality0` returns
`ProbeError::InvalidCr3`.

## Decision

- Both build their mapper with `paging::live_mapper` inside `unsafe`, with
  a `SAFETY:` line: interrupts are disabled (each checks first), only the
  BSP changes the tables, and nothing they call while the mapper lives
  builds another (`iommu_detect::read_unit` maps through the mapper it is
  given; the TPM closure only touches the TPM page).
- `tpm_tis_probe::probe_locality0` and `with_locality0_writable` stay
  safe functions and now document the obligation they cannot check: the
  caller holds no mapper over the live tables, and the `exchange` closure
  builds none.
- Failure lines and errors are unchanged.

## Consequences

- Seven files still build a mapper inline outside the graphics work:
  `amdvi_qemu_smoke`, `apic_timer_smoke`, `iommu_qemu_smoke` and
  `lapic_mmio` (separate failure lines), `ap_ipi_smoke` (silent),
  `hhdm_alias_fault_smoke` and `hhdm_stack_alias` (panic on a bad
  offset). Each needs its own decision about what it reports.
