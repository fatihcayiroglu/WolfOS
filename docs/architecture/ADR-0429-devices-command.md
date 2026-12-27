# ADR-0429: `devices` lists the machine's hardware

## Decision

- Discovery already read every PCI function at boot, but the desktop showed
  only four counts. It now keeps the first 64 functions
  (`wolfos_model::hardware::Inventory`) and counts all of them.
- The terminal's `devices [PAGE]` lists each one: address, vendor and device
  id, a plain name for its class, and what WolfOS does with it.
- The last column speaks only for a normal boot: `ATA PIO` and `boot screen
  only` are in use without DMA; `held` means a driver exists and passed its
  QEMU proofs but is not started, because production DMA stays off; anything
  else says `no driver`. Network parts are matched by exact ids.
- The command reads the boot's list. It never touches configuration space,
  selects no driver and grants nothing (ADR-0114 is unchanged).

## Evidence

Host tests cover the class names, exact matching, a full list, paging and bad
arguments. `make desktop-session-smoke` types the command on the PS/2
keyboard.

## Limits

PCI only: USB devices are not listed, as a normal boot drives no USB
controller. Functions behind PCI segments other than 0 are not found.
