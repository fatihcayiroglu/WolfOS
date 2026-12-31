# ADR-0607: A remapping unit is used by its own registers, not by who made the machine

Status: accepted.

## Context

The normal boot gave its devices (USB, disks, network, sound) to a VT-d or AMD-Vi unit
only when the firmware tables were QEMU's (OEM ID `BOCHS `), only with exactly one
unit, no firmware-reserved DMA memory and no PCI bridge on bus 0. Every physical PC
fails at least one of those: its tables are its maker's, an Intel PC has a unit for the
integrated GPU and one for the rest, and PCIe root ports sit on bus 0. So no device
was ever used outside QEMU, whatever the hardware could prove.

Bedo decided on 2026-12-31 to tie the decision to evidence read at run time, with
the devices staying off wherever any of it is missing.

## Decision

Before anything is written, the unit and the tables must show all of this; otherwise
no device is touched and the reason is logged (`WOLFOS_DEVICES_NOT_USED`,
`WOLFOS_IOMMU_STATUS`) and shown by `hw`.

1. **The unit's own registers** (`wolfos_model::unit_evidence`, VT-d specification
   sections 11.4.1 to 11.4.3), read once with nothing written
   (`WOLFOS_IOMMU_REGISTERS`):
   - the version register answers (major version 1 or more);
   - no required write-buffer flushing (CAP.RWBF clear): the driver never issues it;
   - queued invalidation (ECAP.QI) and interrupt remapping (ECAP.IR);
   - the 4-level table (CAP.SAGAW bit 2) and 48-bit guest addresses (CAP.MGAW);
   - enough domain identifiers (CAP.ND).
   The driver flushes every table line itself, so ECAP.C is not relied on, and it
   invalidates not-present to present changes, so caching mode is handled.
2. **Which unit.** The one unit; or, of several DMAR units, the single segment-0 unit
   that takes every device the others leave out (INCLUDE_PCI_ALL). Devices of the
   other units are left to them as the firmware set them up. Two such units, or none,
   keep everything off. The AMD-Vi path still needs exactly one unit.
3. **Firmware-reserved memory.** A DMAR reserved region (RMRR) keeps the unit off
   only when a device it names is translated by that unit, or when that cannot be
   told (a multi-hop path, a region naming no device, tables that do not resolve).
   A region for the integrated GPU behind its own unit no longer does. AMD-Vi IVMDs
   still keep the unit off.
4. **Bridges.** A bridge on bus 0 no longer keeps everything off. Every bus-0 bridge
   has its Bus Master Enable cleared before the unit translates: a PCI-to-PCI bridge
   with it clear does not forward memory requests upstream (PCI Express Base, Type 1
   Command register), so every device behind it is cut off. Nothing behind a bridge
   is used yet. Bus-0 endpoints the unit translates stop mastering the bus as before;
   those another unit translates are left alone.
5. **The screen.** A display function the unit translates keeps the unit off, unless
   it is one whose picture comes from its own memory (QEMU's Bochs adapter, 1234:1111),
   since an integrated GPU fetches its picture by DMA and would go dark. On an Intel PC
   the integrated GPU is behind its own unit; in VMware or VirtualBox with an emulated
   IOMMU the SVGA adapter keeps the unit off.
6. **No maker.** The firmware tables' maker is no longer read.

Unchanged: x2APIC mode keeps devices off (ADR-0601); the desktop's keyboard, mouse and
clock come from the 8259 PIC through the local APIC's LINT0, which interrupt remapping
does not touch; each device's MSIs go through its own remapping entries; the Ethernet
driver binds only to the 82574L; disks are written only to a WolfFS volume or after
`disk format`, and the live USB flavor uses none (ADR-0604).

## Evidence

- Model tests: each register bit and its refusal, the unit choice for Intel-like
  layouts, reserved regions of the chosen and of other units.
- QEMU (`desktop-devices-smoke`): disks, network and sound behind VT-d and AMD-Vi as
  before; with a PCIe root port on bus 0 and an NVMe disk behind it, the port is
  closed, the bus-0 devices are used and the disk behind the port is not written; with
  `x-oem-id=WOLFPC` firmware tables the devices are used.
- QEMU (`machine-matrix-smoke`): a laptop-shaped DMAR (a GPU unit, a unit for the
  rest, reserved memory for USB and graphics) keeps the unit off for the USB
  controller's memory; without that region the unit is chosen, read, found not
  answering (no unit there in QEMU) and refused, with no bus master stopped.
- Not run on any physical machine, VMware or VirtualBox with an IOMMU yet.

## Limits

- Devices behind bridges (most NVMe disks and network cards on a PC) are not used yet;
  that needs context entries for other buses and the ACS-checked path audit.
- AMD-Vi with several units, or with IVMDs, stays off.
- Firmware that hands over in x2APIC mode keeps devices off.
- Whether a physical unit's faults, timings or quirks match QEMU's is unknown until a
  machine is tried.
