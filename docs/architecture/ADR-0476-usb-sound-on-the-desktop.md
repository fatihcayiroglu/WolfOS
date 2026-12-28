# ADR-0476: USB sound on the desktop

Status: accepted. Extends ADR-0426 and ADR-0474.

## Context

The class driver of ADR-0426 belonged to a proof's controller. The desktop's
USB host left sound devices alone, and the desktop knew one sound device,
chosen when it started.

## Decision

- **One class driver, two hosts.** `usb_audio_stream` has the lanes, the
  pacing and the class's sequences. A host gives it frames, endpoint 0 and
  three commands through the `Driver` trait. The proof and the desktop's host
  run the same code.
- **One sound device at a time**, the first that is plugged in and can be
  used. Another is refused by name and left alone. It has 12 frames of least
  access: what it records lands in frames the controller may only write.
- **The desktop's mixer still sees one device.** `audio_route` puts the USB
  device before the built-in one, for each direction by itself: a headset
  without a microphone leaves the built-in one recording.
- **Plugged in, it takes over** what sounds. The device before it plays out
  what it was given and only then is closed, so no sample is lost. Closed at
  once, it kept 136 ms in QEMU and played them when it was next opened.
- **Pulled out, the next device goes on** with what the mixer has. Programs
  keep their streams and are not told of a gap they did not cause. Only a
  direction in use with no device left ends all streams, as before.
- **Consent is a program's, not a device's.** Moving to another microphone
  asks for nothing new, and nothing recorded stays in the old one's memory.
- **A failure is the device's.** It is reset and tried again like any other
  USB device (ADR-0474) while the sound goes on elsewhere.
- A control request that a device refuses in its status stage halts endpoint 0
  too; the host now lets it go on in that case as well.

## Evidence

Host tests of the route: 400 random orders of coming, going, failing, opening
and closing, after each of which exactly one device has the stream.
`make desktop-usb-sound-smoke` with the normal ISO: one tone goes from the
built-in device to QEMU's UAC1 speaker, back, to a UAC2 headset in software
and back. Put together, nothing is missing at either plugging in and 81 to 82
ms at each unplugging. The headset's microphone is recorded and comes back on
it unbroken, and a recording outlives its unplugging.
`make usb-audio-smoke` and `make usb-audio-iommu-smoke` pass as before.

## Limits

- No physical sound device was tried. The limits of ADR-0426 on formats and
  speeds hold.
- The choice is automatic; there is no setting for it. The buttons of a
  headset, a HID interface beside its sound, are not read.
- QEMU's HDA codec may drop its buffer of 2048 frames while QEMU adds a
  device. The smoke allows for that once, in that device's file only.
