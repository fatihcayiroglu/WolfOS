# ADR-0470: Which devices there are (WolfDeviceManager)

## Context

`devices` showed the PCI functions found at boot, and called a driver "held"
even where one was running. Nothing noticed a card that came or went, and
nothing told whether a device could reach memory.

## Decision

- **A ledger** in `wolfos_model::device_manager` holds each function with its
  driver, whether bus mastering is on, and whether an IOMMU domain of its own
  limits it. Drivers claim and release their device in it.
- **Watching**: the desktop reads the buses there are, a few at a time, once a
  second, and writes nothing. A function missing twice in a row is gone. What
  comes and goes is told in the status bar.
- **`devices stop BB:DD.F`** turns off memory, I/O, bus mastering and the
  interrupt line and reads that back. **`devices reset`** does the same, then
  a function level reset, and restores the addresses. Both refuse a device a
  driver has, displays, bridges, USB controllers (the firmware may play the
  keyboard through one) and an IDE controller.
- **Slots**: the desktop runs ADR-0302's service for the hot-plug ports whose
  host bridge gave the kernel control through `_OSC`. A card nothing owns is
  switched off before its slot loses power. `devices stop` asks the slot for
  this without the button's five seconds, under the same checks. Slots the
  firmware kept are never written to.
- **WolfMonitor's** fourth page lists the devices, their use and their DMA.
- No driver is bound to a card that comes in. That gate is unchanged.

## Evidence

Host tests: cards that come, go, change and fail a read; a full ledger; bridges
that lead nowhere; what may be stopped; the slot request. In QEMU
`scripts/qemu_desktop_slots_smoke.py` runs three machines: slots the kernel
has, slots the firmware kept, and a slot without a power controller.

## Limits

- QEMU's ports only; no physical slot was tried.
- Segment 0, 64 functions and eight slots.
- The addresses of a card that comes in are not assigned, so no driver could
  use it yet. USB devices behind a controller are not listed.
- A function without a reset of its own is not reset; its bus never is.
