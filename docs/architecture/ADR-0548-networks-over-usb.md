# ADR-0548: Networks over USB

Status: accepted.

## Context

The only network device WolfOS drove on a normal boot was Intel's 82574L. Many
machines have another chip or only Wi-Fi, for which there is no driver yet. A
USB adapter, or a telephone that shares its connection, speaks one of three
protocols whoever made it.

## Decision

- **`usb_net` in the model** finds the network in a configuration, and unpacks
  and packs frames: CDC ECM, CDC NCM with 16-bit blocks, and RNDIS. All of it
  is what an untrusted device says. Every place and length is checked, and what
  does not hold together is passed over.
- **All configurations are looked at**, up to four. Common adapters have their
  maker's own protocol in the first and ECM or NCM in the second. NCM is taken
  before ECM and ECM before RNDIS.
- **38 more pages** belong to the USB controller. The 32 for what comes in are
  write-only for it, the 4 for what goes out read-only. They are wiped before a
  device is used and after it is gone. Frames are copied out before anything
  looks at them. There is one such network at a time.
- **A device plugged in goes first** while its cable is in, before a built-in
  one. When it goes, the built-in one takes over. Either change is a new cable
  to the network service: connections end or wait as when one is pulled, and
  another device's address is asked for anew.
- **The network service runs without a built-in device** where there is a USB
  controller. It says that there is no network until one is plugged in.
- **RNDIS asks** three things: to begin, the address, and to get what is meant
  for this machine, a group or everybody. Nothing is offloaded to the device.
  Its own question whether anybody is there is answered.
- Consent does not change: a program reaches this network only if the user
  allowed it, as any other.

## Evidence

- Model tests of the three protocols, with descriptors and transfers cut short
  at every byte and with places and lengths that point elsewhere.
- `make desktop-usb-network-smoke` with the normal ISO behind VT-d. QEMU's
  adapter speaks ECM. An adapter and a telephone in software speak NCM and
  RNDIS, with several frames in a transfer, broken blocks and late answers.
  A 30000-byte page comes over each, also after it was pulled out. The telephone
  is used before a built-in 82574L, which takes over when it goes.

## Limits

- No physical adapter or telephone was tried.
- An iPhone speaks its own protocol and is not used. So are adapters that have
  only their maker's, and all Wi-Fi sticks.
- One frame goes out in each transfer. Speed was not measured on hardware.
- Two networks at once are not used together.
