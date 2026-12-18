# ADR-0132: Kernel PCI configuration reader and bridged-endpoint path report

## Status

Accepted as boot diagnostics. The group audit's path check (ADR-0129)
now runs in the kernel against real configuration space, for every
endpoint behind a bridge. It authorizes nothing: the report takes no
firmware claim, counts no group, and prints `dma=0`. Production DMA
stays denied.

## Context

`group_audit::PciConfigRead` had only host-test implementations, so
the bridge-chain and ACS-hop logic had never seen a real topology.
ADR-0128 gave a read-only ECAM window and ADR-0131 gated it on MMIO
ownership, which is what a kernel reader needs for a port's extended
configuration space.

## Decision

- `driver_security::kernel_pci_config::KernelPciConfig` implements
  `PciConfigRead`: `read_u32` uses legacy mechanism #1 for segment 0
  (any other segment, device >= 32, function >= 8 or a misaligned
  offset reads as absent, which the audit refuses); `with_port`
  borrows `ecam_window::with_function`. A mapping that fails to come
  down sets a flag; every later port read is refused, and the report
  prints `WOLFOS_PCIE_PATH_ERROR mapping_rollback` and stops the boot.
- `group_audit::audit_paths` now takes a segment and a member list;
  `audit_member_paths(group)` calls it unchanged, and
  `audit_function_path` checks one function alone. Neither returns a
  count or reaches the validators.
- `report_endpoint_paths` scans segment 0 in bus order (a bridge's
  window is always seen before the buses it forwards), and for each
  type-0 function on a forwarded bus (up to 16) prints
  `WOLFOS_PCIE_PATH bdf=.. result=isolating|refused reason=.. dma=0`,
  then `WOLFOS_PCIE_PATHS endpoints= reported= isolating=
  windows_complete= dma=0`. It runs only after the ownership check
  is clear, after the port report.
- The PCIe ACS smoke puts one EDU behind each root port. The
  validator requires the EDU behind the ACS port to be refused for
  exactly the missing SV|RR|CR|UF controls, the EDU behind the
  `disable-acs=on` port to be refused for `NoAcs`, on each port's own
  secondary bus, and `isolating=0`.

## What this shows and does not

It shows the path check reading a real (emulated) topology and
reaching the right refusal for each port, with no write. It does not
show isolation: QEMU leaves ACS off and WolfOS never enables it.
Validated on QEMU only; no physical machine has run it.

## Next

Requester-ID aliases (a PCIe-to-PCI bridge in the path, phantom
functions) and multi-function isolation on the root bus are the next
policy inputs. A positive result needs a documented, QEMU-gated ACS
enable with readback, owned through the resource ledger.
