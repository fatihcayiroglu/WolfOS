# ADR-0424: Continuous playback and capture shared by several programs

## Decision

- `audio_ring` tracks one cyclic DMA buffer from the engine's position
  register and a clock. Playback writes only ahead of the engine by a
  margin; capture reads only behind it. An absence longer than one lap
  cannot be told from the position alone, so the clock decides and the
  lane is restarted, never guessed.
- `audio_mixer` gives each stream its own bounded queue. Output is summed at
  32 bits and saturated once. Capture is copied to every reader; a reader
  that falls behind loses half its own queue at once and is told, and the
  others lose nothing.
- `audio_service` hands out at most 12 streams, two per program and
  direction. A program's own volume lies under the master volume.
  `SYS_AUDIO_STATUS` takes a selector for the program's volume, the queued
  bytes and the dry/overrun count; the old zero arguments mean what they
  did.
- Consent is still checked before a handle is looked up. The engine stops
  and its pages are wiped when the last reader closes, exits or loses
  consent. Playback drains what was already accepted.
- An engine fault or an impossible position ends the device for good; its
  pages stay with the proof's teardown.

## Evidence

- Host tests: 20 model tests cover wrap, margins, lost laps, saturation,
  slow readers, revocation, quotas and device replacement.
- QEMU 8.2.2, behind VT-d and AMD-Vi, each with silent and patterned
  input: three programs play 48000 frames together at volumes 100, 100
  and 50 without an underrun, then resume after running dry. The host's
  recording holds all 52096 frames exactly. One recorder keeps every
  frame while a second falls behind and has its consent withdrawn.
  A 150 ms stall restarts both lanes; nothing is left after the end.

## Limitations

QEMU only, inside the sealed translation proof. The normal desktop still
has no admitted audio device. One fixed format, no resampling. No physical
controller has run this code.
