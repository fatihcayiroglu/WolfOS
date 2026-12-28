# ADR-0470: The desktop's devices behind AMD-Vi

Status: accepted. Extends ADR-0435 and ADR-0467.

## Context

A normal boot used its disk, network, sound and USB behind Intel VT-d only.
For AMD-Vi there were proofs with one driver each (ADR-0399), so on a machine
with that unit the desktop ran without any device.

## Decision

- **One session, two units.** `protected_devices` attaches, probes, revokes
  and detaches a device through the `Remapper` trait and does not know whose
  unit it is. `protected_units` holds both: VT-d as it was, and AMD-Vi.
- **Blocked first.** The AMD device table covers every requester of bus 0.
  Before the unit is on, each of its 256 entries refuses all DMA and points at
  an interrupt table of 512 empty entries, without an exception for the I/O
  APIC: the desktop takes no interrupt through it. Once on, the unit is made
  to drop whatever it held of any of them.
- **A sealed attach.** `attach_amdvi_domain` routes one blocked device to its
  domain id and page tables, only on the live unit its owner published, only
  while the device's interrupts are blocked, and waits for the unit to forget
  the old entry. If it cannot, the entry is blocked again and the device is
  never let go of as quiet.
- **Evidence for the binding gate.** `amdvi_isolation` derives the same six
  properties as for VT-d from the unit's registers and the entry read back
  from the table it walks. Any bit this kernel does not write refuses.
- **Which machines.** As ADR-0467: firmware tables of the maker the drivers
  were tried on, one unit, no memory reserved for a device, no PCI bridge. An
  IVRS that names no I/O APIC is taken for a unit without interrupt remapping
  and is not used. Tables of both makers at once: neither is used.
- **The command ring** never ends a batch on its last slot: QEMU 8.2.2 then
  shows a head of the ring's size, not zero, until the next command, and a
  wait for the head never ended. A completion wait that stores nothing fills
  that slot.

## Evidence

Host tests: the attach's refusals and commands, the flush of all devices, the
ring's end, and for the evidence every single bit of an entry flipped. In
QEMU a normal boot behind `amd-iommu` mounts its disk, plays a recording,
fetches a page, lets each device go and powers off; the protected desktop
does the same with USB as well, after which each device, still running, is
aimed at RAM no domain maps, at another device's frame and at a revoked one.

QEMU 8.2.2 logs no I/O page fault for these (ADR-0181), so there the evidence
is that the memory stayed as it was. With VT-d, where a record is demanded for
each, the neighbour's frame is now looked at too.

## Limits

No physical machine was used, of either maker. Device-side translation caches
(ATS), the guest interrupt format and more than one unit are not supported.
