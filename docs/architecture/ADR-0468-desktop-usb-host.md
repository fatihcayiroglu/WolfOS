# ADR-0468: USB keyboards, pointers and a disk on the desktop

Status: accepted.

## Context

The xHCI proofs enumerate devices once, in a fixed order, and stop. The
desktop only knew PS/2, which a machine of today no longer has. A host for
daily use has devices that come and go at any time, that fail one by one, and
that sit behind hubs.

## Decision

- **A host of its own, on the proofs' parsers.** `usb_host.rs` drives the
  controller; what a device says is read by the host-tested `xhci_device`,
  `hid_report`, `usb_boot_hid` and `usb_storage`. `xhci_regs.rs` holds the
  registers and frames it shares with the proofs' driver.
- **Behind the unit like the others (ADR-0467).** The controller is attached
  first and let go last, with 43 frames of least access: what devices send
  lands in frames the controller may only write.
- **Polled from the desktop's loop**, a hundred times a second, by the
  controller's own clock. Each port is a small state machine: settle, reset,
  address, in use. No step waits longer than 500 ms, a disk's command 5 s.
- **A fault stays where it is.** A device that fails is reset and tried twice
  more, then left alone until it is unplugged. A controller that stops is
  reset with its devices, three times at most, and then left stopped. The
  desktop runs on in each case.
- **Nothing stays held.** A keyboard or mouse pulled out lets go of its keys
  and buttons, and the event queue keeps its last places for released keys.
  The host repeats held keys, as USB leaves that to it.
- **Hubs.** USB 2 hubs, three at once and nested, eight ports each; slower
  devices behind a high-speed hub name it as their translator.
- **Tablets are absolute.** A tablet's place is a part of the first screen's
  glass, whichever way that is turned and scaled.
- **A stick is the desktop's disk only when the machine has no other.** It is
  bound to its port. Pulled out, the volume is broken until the next start; a
  stick plugged in later is never written in its place.

A descriptor of type 0x21 is now HID's only in a HID interface: smart card
readers use the number too and were refused as broken.

## Evidence

`make desktop-usb-smoke` with the normal ISO and QEMU's xHCI controller:
typing, a held key, clicks by mouse and tablet, a stick formatted and written
(the host finds the files in the image), a keyboard and a mouse pulled out
while held with PS/2 taking over, both plugged in again, nested hubs pulled
out with what is behind them, a card reader and a sound device left alone,
and an NVMe disk preferred to a stick that then is not written.
`make protected-desktop-smoke` has the controller refused memory that is not
its own.

## Limits

- QEMU only; no physical controller or device was tried. The controller's
  registers have to be laid out as QEMU's are. The translator of a high-speed
  hub is tested as data only: QEMU has no such hub.
- No SuperSpeed hubs, one interface a device (the first), keyboards by the
  boot protocol, no wheel, one disk of 512-byte blocks.
- No USB sound, camera or Bluetooth on the desktop; sound and Bluetooth have
  their own proofs.
