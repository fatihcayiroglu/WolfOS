# ADR-0129: ACS path proof in the group audit

## Status

Accepted for the measured group audit. A firmware isolation group
whose members sit behind bridges can now pass the audit when the
path above each member is a chain of PCI Express ports with the
required ACS controls enabled. Before this, every member behind any
bridge refused. `validate_*` still has no production caller, so this
widens nothing at runtime: production DMA stays denied.

## Context

ADR-0120's group audit refused any member whose bus a PCI-to-PCI or
CardBus bridge forwards, because requester-ID aliasing and
peer-to-peer traffic through a switch could not be excluded.
ADR-0126 added the per-port ACS policy and the path order rule, and
ADR-0128 a read-only window onto a function's 4 KiB configuration
space. The ECAM window maps one page at a time, so a path has to be
checked one port at a time.

## Decision

- `pcie_acs::PathOrder` feeds the path order rule one checked role at
  a time (`push`, `finish`). `audit_path` now uses it and keeps its
  behaviour.
- `group_audit::PciConfigRead` gains `type Port: ExtConfigRead` and
  `with_port(segment, bus, device, function, check)`, which runs a
  check on one function's extended configuration or returns `None`
  when it cannot be reached.
- `audit_member_paths` scans the segment's bridges (at most 128,
  more refuses), and for each distinct member bus:
  - a bus no bridge forwards is a root bus and needs no port, as
    before;
  - otherwise the forwarding bridges, at most 8, must form one chain:
    none CardBus, each secondary bus above its own bus, each port on
    its parent's secondary bus and inside its parent's window, the
    first on a bus no bridge forwards, and the last forwarding
    exactly the member's bus;
  - each port, outermost first, must pass `audit_hop` (a root or
    downstream port with SV, RR, CR and UF supported and enabled, or
    an upstream port), and the roles must pass `PathOrder`. An
    unreachable port refuses;
  - every present function on the member's bus must itself be a
    member, since below a port they share a link.
- Any of these refusals is `GroupAuditRefusal::BehindBridge` at the
  audit. `PathRefusal` names the reason for tests.
- The bus scan goes in ascending bus order, and a valid link puts a
  port above its parent's bus, so the scan yields ports outermost
  first without sorting; a different order fails the link checks.

## Limits

- The ACS reads are a point-in-time readback, like the bus-master
  check. Nothing yet keeps ACS control or bridge bus numbers fixed
  for the life of a bundle; that belongs to the resource ledger rule
  ADR-0120 already names as missing.
- Host tests use a fake configuration space. No QEMU machine with a
  PCIe root port has run this yet, and no physical machine has.
- No kernel implementation of `PciConfigRead` exists yet. The next
  step is one built from legacy mechanism #1 for the 256-byte reads
  and `ecam_window::with_function` for `with_port`.
