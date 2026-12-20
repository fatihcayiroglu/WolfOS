# ADR-0325: Boot diagnostic boundaries and serial status

## Context

ADR-0324 separated the staged graphics contracts from normal boot. The
exact-head warning report still counted default-build diagnostics from the
disposable cooperative context tests, timer contracts, HPET helpers and
temporary page-mapping proof. Their execution was already isolated under
feature conditions, but some of their implementations were built for every
kernel. The COM1 diagnostic shell also lacked a unified view of boot
inventory and live allocator accounting. It silently discarded unsupported
control bytes, potentially reconstructing a valid command.

## Decision

- Match the existing smoke-exit boundary for BSP context-switch roundtrip
  helpers, three-thread and 256-context proofs, PMM stress test and temporary
  page-table mapping fixture. Leave the shared switch primitive, per-CPU
  execution, actual mapper, PMM allocator and all accepted smoke invocations
  unchanged.
- Compile TLB, local APIC timer, HPET and shell contracts with their existing
  consumers. Keep the firmware HPET reservation constant available to ACPI
  regardless of clock features. Retain independent host coverage.
- Extend the compiler-warning comparison by seven configurations covering
  COM1, PS/2, xHCI, APIC timer, remote TLB, HPET interrupt and VirtIO network
  consumers. Do not add any lint suppression or reduce the P0 suite.
- Add the exact read-only COM1 command `status`. It combines CPU count and
  validated framebuffer geometry from successful boot, the immutable PCI
  discovery snapshot and one synchronized PMM statistics snapshot. Checked
  subtraction rejects inconsistent allocator accounting. No PCI rescan,
  register write, power action or device activation is added.
- Poison a serial input line on an unsupported control or non-ASCII byte.
  Backspace cannot clear that poison; CR or LF rejects the line and resets
  the input state. Keep CRLF suppression, legitimate backspace and overflow
  rejection. No malformed byte may be removed to reconstruct a power action.
- Validate real QEMU command output against independent boot records and
  frame conservation; send a malformed halt command over COM1, require
  rejection and verify a clean status command still works. Mutations check
  missing, duplicate, forged and inconsistent records.

## Limits

This remains the opt-in, BSP-only diagnostic shell, not a production user
shell. Status is not an authorization, hardware health or physical-device
test. It reports observed boot inventory and current PMM bookkeeping only;
it is not a device or CPU rescan. The feature-boundary reductions do not
mean all staged warnings have been removed. Full P0 and expanded warning
audit at the exact proposed head are required before merge.
