# ADR-0469: What kind of machine it is (WolfDeviceProfile)

## Context

Power management, the interface for tablets and the device manager need to
know whether they run on a desktop, a laptop, a tablet, a server or a virtual
machine. The firmware says it in several places, none of them reliable.

## Decision

- **Sources**, read once at boot and never written: the SMBIOS structures, the
  FADT's preferred power profile, the battery and lid the DSDT and SSDTs
  declare, and the processor's hypervisor bit.
- **Order**: a virtual machine is one whatever it imitates; then the chassis
  type; then the power profile; then a battery together with a lid. The
  chassis type is overruled only where the other sources agree against it.
- **Fallback**: with nothing known, or tables that are damaged, the machine is
  called unknown and treated as a desktop. No boot fails because of these tables.
- **Bounds**: checksums and every length are checked, at most 16 KiB are read,
  and pages Limine did not map are mapped read-only for the copy alone, never
  where the kernel has RAM.
- **Privacy**: serial numbers and the UUID in the same tables are never read.
  The maker's and the model's name are shown by `device`, not logged.
- **The user's choice** comes first: "Device" in WolfSettings or `device
  laptop`, kept as `device=` in `settings.conf`; "Auto" goes back.
- A profile changes how the machine is treated, never what is checked: it
  admits no driver and no DMA.

## Evidence

Host tests: both entry points with every byte damaged, structures cut at every
length, each chassis type and power profile, contradicting sources, the setting.
`scripts/qemu_desktop_device_smoke.py` boots the normal ISO seven times with
SMBIOS and ACPI tables of its own.

## Limits

- The tables in QEMU are ours. No physical machine has been tried.
- A declared battery may be absent; `_STA` and `_BST` are not evaluated.
- Nothing depends on the profile yet except what shows it.
