# ADR-0430: Bluetooth Low Energy host over USB, translated only

## Decision

- `model/src/bluetooth.rs` is WolfOS's own Bluetooth host: HCI, the three
  fixed L2CAP channels of Low Energy, and an ATT client. It moves no bytes and
  keeps no clock, so host tests drive it with any packet. It scans, connects
  to one device, lists its primary services and reads a value.
- Neither side is trusted. A controller that breaks HCI's rules is an error,
  after which it must be reset. A device that breaks L2CAP's or ATT's rules is
  disconnected and the rule recorded. Lists, messages and answers waiting to
  go out have fixed bounds; names are reduced to printable UTF-8.
- There is no pairing, and so no encryption. Pairing requests are refused and
  a value that needs an encrypted link is reported as such. **Nothing received
  over Bluetooth is taken as input.** A keyboard or mouse may be admitted only
  with an authenticated, encrypted link.
- WolfOS scans and connects from a random non-resolvable address, new each
  time the controller is plugged in. The controller's own is never sent.
- `bluetooth_smoke.rs` carries the packets over the xHCI driver: commands on
  endpoint 0, events on the interrupt endpoint, data on two bulk endpoints.
  USB keeps no order between those, so a device's first data can overtake the
  event that announces the link. Such data keeps its buffer until the event
  has been read, which also holds the device back when all eight are full.
- It exists only behind a remapping unit, through the proofs of ADR-0395 and
  ADR-0399. 34 frames are mapped: 21 read only, 5 write only, 8 both.
- `scripts/usbredir_device.py` holds what every software USB device does; the
  headset of ADR-0426 uses it too. The kernel's seeding moved from
  `net_session.rs` to `entropy_seed.rs`.

## Evidence

`make bluetooth-smoke` boots QEMU 8.2.2 behind `intel-iommu` and behind
`amd-iommu` with `usbredir_bluetooth_device.py`, a full-speed controller in
software. QEMU itself has had no Bluetooth since version 4. On its air are:

- a sensor, whose services, battery and name are read while it sends requests,
  a notification, an indication and a pairing request of its own;
- a keyboard, which refuses its values without encryption and is not used;
- a device whose service list overlaps itself, which is disconnected;
- a name with a terminal escape sequence in malformed advertising data, and
  more beacons than the list holds, which are counted.

A connection nobody answers is cancelled. The controller is unplugged under a
live link and plugged in again, and the scan finds the same devices. The host
checks all 33 commands and 19 ATT questions byte for byte. The unit logs no
fault, and then refuses the probes outside the domain and to a revoked page.

## Limits

- A proof flavor. ADR-0484 brings pairing, encryption and input to the desktop.
- No physical controller or radio was tried. Most need a vendor firmware
  upload first, which WolfOS does not have.
- No pairing, encryption, writes, notifications to programs, classic
  Bluetooth or audio. One connection at a time.
