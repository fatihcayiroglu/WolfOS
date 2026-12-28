# ADR-0480: Bluetooth keyboards and mice on the desktop

Status: accepted.

## Context

WolfOS had a Low Energy host of its own (ADR-0430), as a proof flavor: it
listed devices and read a value, but could not pair, so nothing it received
could be taken as input. The desktop's USB host (ADR-0474) left a Bluetooth
adapter alone.

## Decision

- **`pairing` in the model** pairs by LE Secure Connections, always as the
  side that asks. Legacy pairing and keys shorter than 16 bytes are refused.
  The adapter does the arithmetic on the P-256 curve; the kernel computes the
  codes with RustCrypto's `aes` and `cmac`, in the form without vector code.
- **A keyboard has to take a passkey**: six digits are shown and typed on it,
  so whoever stands between cannot pair in its stead. A device that has no
  keys to type them with is paired without that proof and may only be a
  pointer; a report map that turns out to have keys is then not listened to.
- **The passkey is on the screen alone**, in the status bar and by
  `bluetooth`. No log has it, nor any key.
- **`gatt_input`** reads which reports a device sends and the map that
  explains them, over the encrypted link only. The map goes through the same
  parser as a USB device's, and what is done with the device into the same
  queue: the desktop cannot tell the two apart. Keys that are held are let go,
  and stop repeating, when a device goes out of reach.
- **`bluetooth_devices`** keeps up to eight devices and three links. A device
  that is known is waited for quietly and taken back over a link encrypted
  with its own key; one that hides behind changing addresses is recognised by
  its identity key. What does not answer in time ends its own link, no other.
- **In the USB host** the adapter is a kind of device like the rest: four more
  frames in the controller's domain, one of them written by the device only.
  What it says out of order or malformed makes it start over, a few times.
  What was said over the air is wiped from the frames when it leaves.
- **`bluetooth`**, `bluetooth find`, `bluetooth pair N` and `bluetooth forget
  N` in WolfTerminal; the status bar tells what came of it.
- **Known until the restart.** The key of a pairing would let its holder type.
  There is no sealed storage yet, so it is written nowhere, and devices are
  paired anew after a restart.

## Evidence

Host tests with the specification's own examples for every function, of a
wrong passkey in each round, of answers changed or out of order, of devices
that go silent, forget their key or come back under another address.

`make desktop-bluetooth-smoke` with the normal ISO behind VT-d and an adapter,
a keyboard and a mouse in software, whose side of the pairing is computed by
separate code (`pairing_functions.py`, checked against the same standards).
The passkey is read off the screen's pixels. With another one the keyboard is
refused; with that one it types commands while the mouse clicks windows. It
goes out of reach with a key held, comes back without a passkey, both come
back after the adapter was pulled out, and one that is forgotten is not called
again. The passkeys are not on the serial port. `make bluetooth-smoke` still
runs the bare host behind VT-d and AMD-Vi.

## Limits

- No physical adapter, keyboard or mouse was tried, and no radio. Most
  adapters need their maker's firmware uploaded first, which WolfOS does not
  have; one without LE Secure Connections cannot pair.
- Low Energy only: older keyboards, mice, and every Bluetooth headset use
  classic Bluetooth.
- Keyboards that tell of each key by a bit, media keys and lock lights are not
  supported. Devices are not remembered over a restart. A page in WolfSettings
  is still to come.
