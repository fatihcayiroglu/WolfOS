# ADR-0202: One source for MSI address encoding

Status: proposed (draft PR, awaiting human review)

## Context
Four modules wrote x86 interrupt-message addresses with their own copies of
the window base and field shifts:

- `msi_layout::xapic_message` (EDU MSI, MSI-X affinity, NVMe MSI-X, xHCI)
  and `hpet_timer_plan::fsb_message` (HPET FSB) each validated the vector
  and the physical destination and composed a compatibility-format address,
  line for line the same.
- `vtd_ir::vtd_remapped_msi` (QEMU VT-d proof) and
  `vtd_ir_layout::remappable_msi_address` / `remappable_handle`
  (VT-d IR driver) each composed the remappable-format address.

## Decision
`kernel/src/msi_address.rs` is the single, dependency-free definition of
the window, the fixed physical message (vector 0x20..=0xfe, destination
0..=0xfe) and the remappable format with its inverse. The four modules keep
their public functions and error types and delegate to it. Because these
modules are also compiled alone for host tests, each includes the file with
`#[path = "msi_address.rs"]`, the pattern `acpi_tables` already uses for
`acpi_fadt`; there is still one source text.

No field position changed; the encodings are the ones already documented in
those modules (Intel SDM Vol. 3 10.11.1; Intel VT-d 5.1.5.2 as QEMU 8.2.2
`VTD_IR_MSIAddress` implements it).

Not changed here: the AMD-Vi constant and two literal addresses in the
QEMU IOMMU proof stages, which decode rather than compose messages.

## Evidence
- All existing tests of the four modules pass unmodified.
- New tests: fixed messages accept and refuse the same vectors and
  destinations as before; no fixed address decodes as remappable; every
  16-bit handle round-trips through the remappable format.
- `make test` rc 0 (2857 Rust, 1145 Python, 0 failed, 0 ignored); kernel
  builds for every feature that compiles these modules. Host tests only;
  emulator evidence comes from the existing MSI, MSI-X, HPET and VT-d IR
  smokes in CI. No hardware claim.

## Update (2026-12-16): AMD-Vi users
`amdvi_ir::AMDVI_MSI_ADDRESS` is now `msi_address::MSI_ADDRESS_BASE`, with a
compile-time check that destination mode stays physical (QEMU refuses
bit 2 set). The AMD-Vi QEMU smoke's compatibility-format message comes from
`msi_address::fixed_physical`, so its vector and destination are checked by
the same rule as every other fixed MSI; an APIC ID of 0xff is now refused
instead of encoded. `vtd_ioapic_stage` keeps its own expression: it decodes
an I/O APIC remappable RTE (handle bits and format bit, no SHV) and is not
the same encoding as `msi_address::remappable`.
