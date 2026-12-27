# ADR-0426: USB Audio Class 1 and 2 behind the mixer

## Decision

- `model/src/usb_audio.rs` reads a configuration, builds the class requests
  and packs samples. It is pure and tested with every single-byte change of
  two descriptor sets. It offers only what WolfAudio carries exactly: 48 kHz
  PCM of 16 to 32 bits, stereo out, stereo or mono in. Another format, rate
  or class version (3.0) is refused by name, never approximated.
- One isochronous transfer is one service interval. About 32 ms are always
  queued; playback is silence while nobody plays. Transfers start as soon as
  possible (SIA) and are numbered, so an event names exactly which are done.
- An asynchronous sink's feedback endpoint sets the frames in each packet,
  within one frame of nominal; a value that is no speed near 48 kHz is
  ignored. The mixer is thus paced by the device, not by the CPU's clock.
- `Backend::low` tells the mixer when a device must be fed. A USB packet is
  fixed 32 ms before it is played, so a USB device asks earlier than HDA.
- Capture's endpoint exists only while a program with consent records.
  Closing it stops the endpoint, drops it from the controller, returns the
  interface to setting 0 and wipes the packets and the queue.
- The device's own mute is cleared and its volume set to its largest;
  volume is WolfAudio's. A request the device stalls is not fatal: endpoint
  0 is reset and goes on after it.
- Unplugging ends every stream through the backend's generation, disables
  the slot and wipes its memory. The service then answers `NoDevice`.
  Plugging in waits 100 ms, resets the port and enumerates again. Old
  handles stay dead. 500 failed transfers in a row end a device too.
- `parse_configuration` counts interfaces, not alternate settings.

## Evidence

`make usb-audio-smoke` boots one kernel twice on QEMU 8.2.2, side by side:

- QEMU's `usb-audio`: full speed, UAC1, playback only. QEMU writes a WAV.
- `scripts/usbredir_audio_device.py`, a high-speed UAC2 headset in software
  behind QEMU's `usb-redir`: 24-bit asynchronous playback with feedback, a
  24-bit microphone, a clock behind a selector, one control it stalls.

On each, a 36000-frame sound plays, a second program joins it at volume 50,
the device is unplugged in the middle of a sound, plugged in again and plays
9600 frames more. On the headset a program is first refused the microphone,
then records 12000 frames and plays them back. The host compares every
sample with the exact sum, or with what the microphone said, and checks that
200 ms of packets carry the 48.25 frames a millisecond the headset asked
for. Lost or repeated frames, dropped input and failed transfers fail the
run.

## Limits

- Only the proof's controller exists, so nothing here is offered on a
  normal boot. ADR-0427 runs the same proof behind an IOMMU.
- One device, on a root port, at full or high speed. No SuperSpeed, no
  implicit feedback, no audio class interrupts (a volume knob), no service
  intervals above 1 ms, and no capture packets above 1 KiB.
- Opening a stream and enumerating wait for the device, for a bounded time.
  A production driver must do both without holding up the desktop.
- The headset is software that follows the specification as we read it, and
  its clock is the guest's. No physical USB audio device was tried.
