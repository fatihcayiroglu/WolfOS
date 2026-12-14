# ADR-0137: Report each endpoint's Phantom Functions state at boot

## Status

Accepted. The kernel change runs in the q35 ACS smoke under QEMU TCG;
the expected lines below are what the validator requires, and the CI
run of this branch is the evidence. Emulator validation only, not
physical hardware. Production DMA stays denied.

## Context

ADR-0133 refuses a group if any member has Phantom Functions Enable
set, but its only evidence was host tests: the q35 ACS smoke's
endpoints are conventional EDU devices, so no QEMU run ever read a PCI
Express endpoint's Device Control through the kernel's own
configuration reader.

QEMU 8.2.2 gives a modern virtio-pci device on a PCI Express root port
an endpoint capability (`pcie_endpoint_cap_init` in
`hw/virtio/virtio-pci.c`, saved with its SHA-256 sum under
`refs/qemu-v8.2.2/` in the WolfOS project folder). Device Control
starts with Phantom Functions Enable clear, and nothing in WolfOS
writes it.

## Decision

- `group_audit::phantom_state` exposes the exact read the audit uses
  (legacy configuration reads through `LegacyHeader`). The audit's own
  check now calls it, so the report and the refusal cannot drift.
- The kernel's boot path report prints
  `phantom=conventional|disabled|enabled|absent|malformed` on each
  `WOLFOS_PCIE_PATH` line, before the path result. It reads only.
- The q35 ACS smoke adds a third root port (ACS, address 0x12) with a
  `virtio-rng-pci` device behind it. The validator now requires three
  ports, three refused paths, `phantom=conventional` for both EDUs and
  `phantom=disabled` for the virtio endpoint, and still
  `isolating=0 dma=0`.

## Consequences

- One QEMU line now shows the kernel walking a real PCI Express
  endpoint's capability list and reading its Device Control.
- `phantom=enabled` cannot be produced by QEMU (it never sets the bit),
  so the refusal path remains host-tested only.
- New host test `phantom_state_is_what_the_boot_report_prints`, and
  validator negatives for a wrong, missing or swapped phantom field.
