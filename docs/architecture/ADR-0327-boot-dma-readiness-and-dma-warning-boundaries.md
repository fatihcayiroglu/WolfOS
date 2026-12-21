# ADR-0327: Boot DMA readiness, and DMA code compiled only for its consumers

## Context

The boot isolation map (ADR-0319, ADR-0323) records which firmware unit
claims each PCI function and what the live unit reports. It does not
read the function itself: whether it is mastering the bus, has interrupts
unmasked or transactions pending, or uses requester IDs other than its
own. Those readbacks existed only inside the group audit, which runs
behind an OS-enabled unit token that production never mints.

The VT-d, AMD-Vi and DMA policy modules (`iommu_backend`, `vtd_ir`,
`amdvi_ir`, `dma_protection`) and five driver-security submodules carried
module-wide `allow(dead_code)`. An allowed item also counts as a use of
everything it reaches, so the allowances hid more than their own
modules: the frame-release path of the PMM, for example, looked used in
the default kernel only because allowed IOMMU table code reached it.

## Decision

### Boot readiness (runtime)

- The isolation map's own walk measures every function it classifies,
  once, through the kernel's read-only configuration reader: Bus Master
  Enable (two reads), Transactions Pending, interrupt masking (INTx and
  every MSI/MSI-X capability) and Phantom Functions. Segment 0 uses
  legacy reads; a nonzero segment is read through its approved ECAM
  window, and a window that cannot be unmapped stops the boot.
- When a firmware claim names a complete isolation group, the group's
  first member runs the hardware half of the group audit
  (`audit_group_hardware`): distinct members, an isolating path,
  presence, endpoint headers, siblings inside the group, no other member
  able to master the bus and no requester aliases. The binding gate's
  `audit_group` is now exactly that hardware audit preceded by its claim
  and unit checks, so the two cannot drift apart.
- `WOLFOS_DMA_READINESS` summarises the counts and
  `WOLFOS_DMA_GROUP_READINESS` reports each audited group. Neither is
  evidence: no unit is OS-enabled at boot, so no proof bundle can exist
  and DMA stays denied. A rollback, a group that resolves differently on
  its second lookup, or counts that disagree with the isolation map stop
  the boot.

### Compiler boundaries

- Remove the module-wide allowances from the four DMA modules and from
  `dma_validator`, `group_audit`, `register_readback`,
  `function_presence`, `pcie_acs`, `driver_lifecycle`, `bar_window` and
  the item allowances in `iommu_backend`, `driver_security` and
  `driver_admission`.
- Compile each item only where a consumer exists, measured per item over
  42 kernel configurations: the QEMU VT-d, AMD-Vi, NVMe-IOMMU and hot-plug
  proofs, the host tests, or the default kernel. Enum variants, fields,
  match arms and imports follow the same measurement, and every
  configuration that uses an item keeps it. The PMM release path is
  compiled with `smoke-exit`, which every flavor that releases frames
  enables; the default, serial-shell and PS/2 kernels never release a
  frame today.
- `IommuMmioWindow`'s 32-bit trait accessors are compiled only where a
  32-bit register consumer exists. Removing the inherent method alone
  had turned the AMD-Vi trait method into unconditional recursion; the
  lint caught it, and the trait now matches its implementations.
- No new lint allowance, no deleted functionality and no disabled test.

## Limits

QEMU's DMAR and IVRS enumerate no complete isolation group, so the
group hardware audit runs at boot only on firmware that names one; QEMU
exercises the per-function readings on every boot and host tests cover
the group audit. Nothing here was run on physical hardware. Production
still has no native driver loader, fault-report producer or OS-enabled
unit: those items stay compiled for their tests and QEMU proofs, not for
the default kernel.

## Acceptance

Host tests cover a group led once by its first member, skipped
incomplete claims, the hardware refusals and the unit check the boot
audit leaves out, and a tally that must stay consistent. The VT-d and
AMD-Vi QEMU validators require one readiness summary per boot, after the
isolation map, matching its function count and reporting no group. Every
one of the 157 kernel feature configurations must compile, with no
configuration showing more visible warnings than main.
