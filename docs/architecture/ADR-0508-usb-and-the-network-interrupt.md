# ADR-0508: USB and the network interrupt

## Context

ADR-0507 lets the first processor sleep past the clock's ticks when nothing has
to be asked. Behind a remapping unit something always had to be: the USB host
and the network's driver were polled 100 times a second, for the unit let no
device interrupt. A laptop with a USB mouse would never have slept.

## Decision

- **The interrupt says only that there may be something.** It counts and ends
  the processor's sleep. What came is found out from the desktop's loop by the
  same code as before, so nothing new runs in an interrupt and a false or
  repeated one does no harm.
- **One message for one device.** The unit still lets no interrupt through but
  those of `Remapper::let_ring`: with VT-d one remapping entry, taken from that
  device's requests only; with AMD-Vi a table of the device's own, moved to by
  the sealed `route_amdvi_interrupts`, whose other 511 entries stay empty. All
  other devices keep the table that lets nothing through. Both are given back
  once the device has stopped, before its domain is detached, and the unit's
  shutdown checks that nothing is left.
- **The proof still holds afterwards.** The isolation evidence that allowed the
  device its DMA is read from the unit again after the change. For AMD-Vi it now
  accepts the device's own table only if it was just read to hold that one entry
  and nothing else. A device that fails this is not started.
- **MSI, or MSI-X entry 0** (`device_bell.rs`), written with the unit's message
  and read back. The driver has the device send it: the xHCI controller by its
  interrupter 0, the 82574L for received frames, a changed link and lost frames;
  both at most 4000 times a second.
- **It has to prove itself** (`model/src/device_bell.rs`). At the start the
  drivers have the device interrupt once (a no-op command; the cause-set
  register). Until that arrived the device is asked at each tick as before, and
  so it is for good once something was found that no interrupt told of within
  two ticks. Even a trusted device is looked at once a second.
- **Ticks where time matters.** The clock's ticks are kept for a USB port that
  settles, a key held down, a finger held on a screen, streams of sound and
  pictures (whose transfers do not interrupt then), Bluetooth, and a network
  that sends, looks up names or has just come up.
- **Sleep in S3** needs nothing of its own: the devices are closed before and
  attached anew after, with their messages.

## Evidence

- `make desktop-idle-smoke` on QEMU q35, behind VT-d and behind AMD-Vi: with a
  USB keyboard and an online network the first processor uses 0.25 to 0.5
  percent of a host CPU (2.0 before) and sleeps past four fifths of the ticks
  (none before). Keys typed on the USB keyboard at any moment of the second are
  answered within 0.1 s, as before.
- Host tests: the bell's trust, the 82574L's registers, the move between AMD-Vi
  tables with its refusals and a unit that does not answer, what of the network
  stack cannot wait.

Later: the network controller keeps its interrupts apart. A look in between took the
cause of one it still held back, so none came, and a busy controller was taken for
one that does not ring and polled from then on. Such a look now says nothing against
it, unless sixteen follow each other without a ring. Host test.

## Limits

**QEMU only; no physical unit, controller or machine's power was tried**, and
the devices are used at all only on machines these drivers were tried on.
Disks and the sound controller are still polled while they work, which is the
only time they are asked. A Bluetooth adapter keeps the ticks for as long as it
is plugged in. All interrupts go to the first processor.
