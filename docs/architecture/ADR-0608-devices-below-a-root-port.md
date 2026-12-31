# ADR-0608: A desktop device below a root port, with the port's ACS controls on

Status: accepted.

## Context

ADR-0607 closed every PCI-to-PCI bridge on bus 0 and used only the devices on bus 0.
On a physical PC most NVMe disks and network cards sit below a PCIe root port, so they
were never used. The group audit (ADR-0129) already proves a path through ports, but it
requires each port's ACS controls (Source Validation, P2P Request Redirect, P2P
Completion Redirect, Upstream Forwarding) to be on, and ADR-0130 kept WolfOS from ever
writing them. Firmware usually leaves them off; QEMU 8.2.2's root port offers them and
clears them at reset. Without a write, no device below a port could pass.

Bedo decided on 2026-12-31 that WolfOS may turn those four controls on itself, only on
the root port above a device it is to drive, reading the register back.

## Decision

1. **One function of each kind on any bus.** The desktop looks for its device kinds on
   every bus of segment 0, not only bus 0. Two functions of one kind leave that kind out
   (`reason=several_of_this_kind`).
2. **Alone, right below a bus-0 root port.** A device not on bus 0 is kept only when one
   bus-0 bridge forwards its bus and that bridge's secondary and subordinate bus are its
   bus (`behind_a_switch`, `bridges_overlap`, `no_bus0_bridge_above` otherwise).
3. **The port's ACS controls on.** Once MCFG is approved, with interrupts off,
   `ecam_window::enable_root_port_acs` maps the port's configuration page writable for
   one call. `pcie_acs::acs_enable_plan` reads the page: it must be a root port whose ACS
   Capability offers all four controls (PCI Express Base, ACS Capability and Control
   registers, the same bit for bit). Exactly the 16-bit ACS Control register is written,
   with those four set and every other control as it was, and it must read back so. A
   port without ACS or without one of the four is refused and nothing is written
   (`root_port_without_acs`, `root_port_acs_incomplete`, `root_port_acs_did_not_stick`).
   This is the only configuration write the ECAM window makes.
4. **The path audited.** `audit_alone_below_port` runs the group audit's path check for
   that one function: every port above passes the ACS hop and order checks, nothing else
   answers on its bus, it is a type-0 endpoint, and phantom functions are off. A refusal
   leaves the device out with the reason (`port_without_acs`,
   `another_function_on_its_bus`, `not_an_endpoint`, `requester_id_aliases`). An ECAM
   mapping that does not come down stops the boot.
5. **A context table for its bus.** The VT-d unit's root table points at a context table
   for bus 0 and one for each other bus a kept device sits on; nothing else on any bus
   has a context entry, so the unit refuses all of it. AMD-Vi's device table is indexed
   by the whole requester ID already.
6. **The port forwards only while the device is driven.** Every bus-0 bridge is still
   closed first (ADR-0607), and the device itself is stopped. The port's Bus Master
   Enable is set after the device's domain, mappings and isolation evidence are in place,
   right before the device is started, and cleared, and read back clear, as the device is
   stopped and before its translations go. A port that does not read back as asked is
   a device not proven quiet.

`WOLFOS_DEVICE_BELOW_PORT name= bdf= port= acs=turned_on|already_on` records each kept
device.

## Consequences

- A disk or network card alone below a root port with standard ACS can be used on a
  physical PC. This was shown only in QEMU (`scripts/qemu_desktop_devices_smoke.py`
  case 5); no physical root port has been tried.
- Root ports without the standard ACS capability, as on many Intel chipsets, still keep
  their devices out. Devices below a switch, behind a PCI bridge, or sharing a bus with
  another function are still out.
- Two disks of one kind keep both out, where before one on bus 0 could be used.
- No port is written on a machine whose firmware tables already leave the unit unused.
  A unit its own registers refuse later (ADR-0607) is found only after the write, so
  there the controls are on with no device driven. They stay on after shutdown too;
  either way they only narrow what devices may do.
