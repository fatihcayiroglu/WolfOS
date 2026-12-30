# ADR-0555: Windows programs play by WASAPI and DirectSound too

Status: accepted.

## Context

WolfBridge had `winmm` alone (ADR-0521). Programs since 2007 ask the class of
multimedia devices for sound first, and most games before that call DirectSound.
Those that do not fall back on `winmm` stayed quiet or did not start.

## Decision

- **One mixer.** `user/win/src/sound.rs` mixes what `winmm`, WASAPI and DirectSound
  play into the program's one WolfAudio stream. The kernel gives nothing new, the
  person sets the volume, and the microphone is asked for as before.
- **WASAPI** (`wasapi.rs`): the devices, their names, and streams to and from them with
  their events, clock and volume. A stream shares the device: one that wants it alone,
  and one that wants to hear what others play, are refused.
- **DirectSound** (`dsound.rs`): buffers that are read while the program writes, several
  that share their samples, volume, side and rate, and events for places in them.
  *Where it is played* is what was mixed last: a program that writes behind it is never
  overtaken by the up to 42 ms that wait ahead.
- **What there is not is said**: sounds in a space, effects, recording by DirectSound, and
  the turn before all others that `avrt` hands out.
- `com.rs` has what such objects have in common; `CoCreateInstance` knows these classes.

## Evidence

- `scripts/windows_sound_smoke.py` in `make protected-desktop-smoke`, for 64-bit and
  32-bit programs. The host's recording must hold every sample: `voice.exe` plays a
  buffer below its height and more so on one side, its samples at half the rate, a ring of 0.4 s
  written for 2.4 s while it is played, and floating point by WASAPI at half its
  volume; the published SDL2 plays one tone by each of the three ways. What WASAPI
  recorded is what the microphone was given.
- `cargo test -p wolfos-winpe`: decibels.

## Limits

- QEMU only; no physical sound device was tried.
- A stream's latency is said without the up to 200 ms a device may hold.
- Not there: XAudio2, `IAudioClient3`, sessions, a device's own volume, sounds that are quiet
  while their window is not in front.
