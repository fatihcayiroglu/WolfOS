# ADR-0601: Starting when firmware hands over in x2APIC mode

Status: accepted.

## Context

Much newer firmware, on Intel machines with VT-d interrupt remapping in particular,
starts the operating system with every local APIC already in x2APIC mode. In that mode
the xAPIC page at `0xfee00000` is no longer the local APIC: its registers are MSRs.
WolfOS used the page only, so on such a machine the boot stopped at once with
`WOLFOS_LAPIC_MMIO_ERROR no_xapic_base` (ADR-0600). Leaving x2APIC mode is not an
option: it needs the APIC switched off first, and firmware chose the mode for a reason.

QEMU 8.2, which CI and Ubuntu 24.04 have, does not emulate x2APIC under TCG; QEMU 9.0
and later do.

## Decision

- **The registers are reached either way.** `x2apic_layout` (host-tested) maps each
  xAPIC register offset to its MSR as the Intel SDM, Volume 3A, 11.12.1.2 lays them out
  (`0x800 + offset / 16`), says which are read-only there, and has no MSR for those the
  mode drops (destination format, arbitration, remote read, the command's upper half).
  The interrupt command is one 64-bit MSR with the whole 32-bit destination, and it has
  no delivery status to wait on.
- **The boot checks the mode it finds.** The BSP's ID and version are read from their
  MSRs when IA32_APIC_BASE says x2APIC (`WOLFOS_LAPIC_X2APIC_OK`); otherwise the page is
  checked as before. Nothing switches a mode.
- **The desktop's processors follow the BSP's mode.** `ap_desktop` reads and writes its
  local APIC through MSRs in x2APIC mode and maps no page; an AP whose mode differs from
  the BSP's is not used. Timers, recall and wake IPIs, the INIT and start-up IPIs of the
  machine's sleep, and the saved registers all go the same way.
- **Devices stay off in x2APIC mode.** The remapping tables name processors in the xAPIC
  format, which x2APIC destinations need the unit's extended interrupt mode for; until
  that is built the unit is not used (`local_apic_in_x2apic_mode`), and the desktop says
  why as for any other refusal.
- **A flavor tests it.** `x2apic-handover` is the normal desktop with the bootloader
  asked to put every processor in x2APIC mode, which stands in for such firmware.
  `make x2apic-desktop-smoke` builds QEMU 9.2 from its release tag
  (`scripts/build_qemu_x2apic.sh`) and runs the whole desktop session on it.

## Evidence

- Host tests: the MSR map against the manual's table, read-only registers, the 64-bit
  command, IDs past 255 and the refused broadcast.
- QEMU 9.2 (TCG, built here): with both processors in x2APIC mode the whole desktop
  session passes, programs on the AP included, and the machine powers off. The normal
  ISO's session passes as before.
- No physical computer in x2APIC mode has run it.

## Limits

- Devices are not used in x2APIC mode.
- The bootloader's x2APIC mode is QEMU's emulation; real firmware's handover is
  untested.
