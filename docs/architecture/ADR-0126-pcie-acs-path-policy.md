# ADR-0126: PCIe capability walk and ACS path policy

## Status

Accepted as a staged, host-tested module
(`kernel/src/driver_security/pcie_acs.rs`). No production caller.
The group audit (ADR-0120) still refuses every device behind a
bridge, because the reader this module needs, extended configuration
space through ECAM from the ACPI MCFG table, does not exist yet.
Production DMA stays denied.

## Context

ADR-0120 refuses any group member behind a bridge: a conventional
bridge forwards DMA under its own requester ID, and a PCIe switch
without Access Control Services lets peers reach each other without
passing the IOMMU. Bedo's P2 direction asks for PCI topology and
alias audits. The first piece is a pure, read-only decision over one
function's configuration space and over a root-to-endpoint chain.

Sources: register offsets, capability IDs, field positions and ACS
bits come from the PCI register definitions saved as
`refs/pci_regs.h` (SHA-256 in `refs/SHA256SUMS`): status bit 4
(capability list), pointer at 0x34, PCI Express capability ID 0x10
with Device/Port Type in flags bits 7:4 (0 endpoint, 1 legacy
endpoint, 4 root port, 5 upstream, 6 downstream, 7 PCIe-to-PCI, 8
PCI-to-PCIe, 9 RC endpoint, 10 RC event collector), extended headers
from 0x100 with ID 15:0 and next 31:20 (low two bits reserved), ACS
extended capability ID 0x0d with capability at +4 and control at +6
(SV 0x1, TB 0x2, RR 0x4, CR 0x8, UF 0x10, EC 0x20, DT 0x40). No code
is copied.

## Decision

- `ExtConfigRead` reads one function's 4 KiB as aligned dwords. It
  has no write method. All ones is treated as absent.
- `pcie_role` walks the legacy list at most 48 steps, requiring
  pointers at or above 0x40 and dword-aligned.
- `find_ext_capability` walks from 0x100 at most 960 steps,
  requiring pointers at or above 0x100 and dword-aligned. Order is
  not architectural, so a backward pointer is allowed; the bound
  ends any loop with a refusal.
- `audit_hop`: a root port or switch downstream port must have
  SV, RR, CR and UF each both supported and enabled; a switch
  upstream port passes through; either bridge type refuses as a
  requester-ID alias; any other role refuses.
- `audit_path` (root port first): an empty path is a root-bus
  device; otherwise it must start at a root port and every switch
  must appear whole (upstream then downstream). One weak port
  anywhere refuses the path.

This policy is ours and conservative. TB, EC and DT are not
required. A function that lacks ACS but has no peers is still
refused.

## Consequences

- Nothing changes at run time: no caller, no new register access.
- Next pieces, in order: an ACPI MCFG parser and a read-only ECAM
  window (reads only, mapped uncached, bounded to the segment's bus
  range); a topology walk that builds each endpoint's path from
  bridge secondary/subordinate bus numbers; then the group audit
  accepts members behind switches only when `audit_path` passes,
  while conventional bridges keep refusing.
- Host tests: 174 pass (5 warnings, unchanged). A 20-mutant run over
  the module kills all 20; the mutant that drops the extended-walk
  bound is killed by hanging the loop test, which was stopped by
  hand.
