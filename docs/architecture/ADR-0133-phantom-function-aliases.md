# ADR-0133: Refuse group members with Phantom Functions enabled

## Status

Accepted. Host-tested only: the group audit has no production caller
and production DMA stays denied. No QEMU run in this change reads a
PCI Express endpoint's Device Control (the q35 ACS smoke's endpoints
are conventional EDU devices).

## Context

The group audit (ADR-0120) checks that every requester ID a claim
names is a present endpoint, that every present sibling function is a
member, that no peer can master the bus, and (ADR-0129) that each
member's path isolates it. A PCI Express function can still issue
requests under requester IDs it does not own. With Phantom Functions
Enable set in Device Control, the function borrows unused function
numbers of its own device as extra tag bits, so its DMA arrives at the
IOMMU under requester IDs that a firmware claim for the device's
function 0 does not necessarily name. Bridge aliasing is already
refused as `RequesterIdAlias` (ADR-0126).

Register facts come from the Linux UAPI header saved as
`refs/linux-v6.12/pci_regs.h` with its SHA-256 sum in the WolfOS
project folder: Device Capabilities at PCI Express capability + 0x04
(Phantom Functions Supported, bits 4:3), Device Control at + 0x08
(Phantom Functions Enable, bit 9, 0x0200). No code is copied.

## Decision

- `pcie_acs::phantom_functions` walks the legacy capability list
  (bounded, the same walk the ACS hop check uses) and reads Device
  Control. A function with no PCI Express capability is
  `Conventional`. A capability placed so high that Device Control
  would leave the 256-byte space, a malformed list, or all ones at
  Device Control refuses.
- `audit_group` checks every member, the target included, through
  legacy configuration reads only (`LegacyHeader`, which reads all
  ones above 0x100). Phantom Functions Enable set refuses the whole
  group as `PhantomFunctionsEnabled`; a list that cannot be walked
  refuses as `CapabilityListMalformed`.
- Only the enable bit decides. Supported-but-disabled is not an alias,
  because WolfOS never sets the bit. Nothing writes Device Control.

## Consequences

- A group whose member firmware left Phantom Functions enabled is
  refused instead of being admitted with unnamed requester IDs.
- Five new host tests (two for the walk, three for the audit) and a mutation run (11 of 12
  meaningful mutants killed; the survivor makes `LegacyHeader` read
  zero above 0x100, which no walk can reach because the bound check
  stops first) cover the rule.
- Still open: a QEMU run with a PCI Express endpoint whose Device
  Control is read and reported, and physical-hardware validation.
