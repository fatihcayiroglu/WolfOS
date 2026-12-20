# ADR-0318: PCI capability, link and error inventory

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

Several modules each walked one capability for their own needs: the
ACS port audit, the MSI layout, the slot capability lookup and the
virtio vendor capabilities. Nothing reported what a function is, how
its link trained, or whether it is already signalling errors.

On real hardware, three questions come first when a device misbehaves:

- Did the link train at the speed and width its slot supports?
- Is the device already reporting an uncorrectable error?
- What interrupts and power states does it offer?

## Decision

1. **One read-only walker.** `driver_security::pci_capabilities`:
   - It walks the standard list from 0x34 and the PCI Express extended
     list from 0x100.
   - Each walk is bounded, and it refuses rather than guesses on:
     - a pointer into the header;
     - an unaligned pointer;
     - an extended pointer outside 0x100..0x1000;
     - a loop;
     - an all-ones read;
     - two PCI Express capabilities.
   - It decodes:
     - PCI Express type;
     - the link's maximum and negotiated speed and width;
     - Data Link Layer Link Active;
     - Device Status error bits;
     - AER uncorrectable status with its mask and severity, and
       correctable status with its mask;
     - power management D-state, D1 and D2;
     - MSI vectors, 64-bit addressing and per-vector masking;
     - MSI-X table size.

   Encodings come from `refs/pci_regs.h`.
2. **Nothing is cleared.** AER and Device Status are write-one-to-clear,
   and AER belongs to the firmware unless `_OSC` grants it. WolfOS asks
   only for hot-plug and the PCI Express capability (ADR-0300), so it
   only reads them.
3. **Degraded links.** A link is degraded when it trained below the
   lower of the two ends' maxima. A slower part is not degradation; a
   bad slot, riser or cable is. Each function is compared with the
   port above it.
4. **Boot inventory.** `report_device_inventory` runs after the slot
   report on every boot with a usable ECAM. It prints:
   - one `WOLFOS_PCI_CAPS` line per function, for the first 32;
   - a `WOLFOS_PCI_INVENTORY` summary: functions, PCI Express
     functions, extended lists read, degraded links, AER reporters,
     AER errors, Device Status errors, fatal errors, malformed lists and
     `cleared=0`.

   A function ECAM cannot reach is read through legacy configuration,
   and its extended list is reported as unreadable.
5. **Hot-plug.** Each function of a hot-added card gets a
   `WOLFOS_PCI_CAPS` line, compared with its slot's port.
6. **Refusals before address space.** A function whose capability list
   is malformed, or that already reports a fatal error, is not given
   address space (ADR-0311/0315). The refusals are
   `CapabilitiesMalformed` and `FatalError`. A fatal error is Device
   Status' Fatal Error Detected, or an unmasked uncorrectable AER error
   that the severity register makes fatal.

## Verification

- **Host** (`pci_capabilities.rs`):
  - a QEMU-shaped root port is listed and decoded;
  - link speed and width are compared with both ends, and a down link or
    an undefined encoding says nothing;
  - AER tells fatal from non-fatal from masked, and an all-ones register
    is a failed read;
  - Device Status, power management and MSI are decoded;
  - each malformed list is refused;
  - conventional functions and empty lists are handled;
  - names.
- **QEMU** (hot-plug proof):
  - The summary must read `links_degraded=0 fatal=0 malformed=0
    cleared=0`, with at least three PCI Express functions, three
    extended lists read and three AER reporters.
  - Each of the three root ports must report `type=root_port` with
    `aer` in its extended list.
  - Each hot-added function must get a capabilities line, with no
    refusal.
- **Physical hardware.** None. The degraded-link and fatal-error paths
  have host evidence only.
