# ADR-0605: The desktop starts on a machine without an HPET

Status: accepted.

## Context

The normal boot set up the HPET for the network session's waits before the desktop and
stopped the boot when there was none (`WOLFOS_E1000E_TEST_FAILED`). VirtualBox's default
chipset (PIIX3) has no HPET unless it is turned on, and some physical firmware leaves it
off, so WolfOS stopped there before reaching the desktop.

## Decision

- In the normal desktop a missing HPET is logged as
  `WOLFOS_NETWORK_UNAVAILABLE reason=no_hpet_clock` and the boot goes on.
- Without the clock no network device is started (neither Ethernet behind a unit nor a USB
  adapter); the desktop runs offline. Everything else that reads the HPET already takes
  its absence (the sleep paths count instead).
- The network proofs' own flavors still stop without it, as before.

## Evidence

- QEMU: the matrix gains VirtualBox's defaults (PIIX3 with `hpet=off`, VMSVGA, e1000, two
  CPUs) under BIOS and EFI: the desktop comes up, the terminal answers and the machine
  powers off. The whole desktop session smoke also passes on q35 with `hpet=off`.
- Not run in VirtualBox itself or on a physical machine yet.

## Limits

- No network without an HPET; a clock from the local APIC timer or the TSC could serve
  later.
