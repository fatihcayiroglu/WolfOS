# ADR-0521: Windows programs play, record and keep time

## Context

WolfBridge had no `winmm.dll`. Programs that link to it did not start at all,
many of them for one beep or for `timeGetTime`.

## Decision

- **`waveOut` and `waveIn` run on WolfAudio's own calls** (ADR-0420, ADR-0425).
  The kernel gives nothing new. The person allows the microphone as for every
  program, and it is open only while the program listens.
- **A thread of WolfBridge's own** mixes all that the program plays into one
  stream, 42 ms ahead, and calls the program back. It begins with the first
  sound or timer, and the program does not live on for it.
- **Every plain form of samples** (8, 16, 24, 32 bits, 32-bit floating point, 1
  to 8 channels, 1 to 384 kHz) is brought to 48 kHz stereo on straight lines
  between samples. This is in `user/winpe` and tested on the host.
- A buffer is given back when the device has all of it, so that there is time to
  fill it again. What `waveOutGetPosition` says, and when `PlaySound` and `Beep`
  are back, goes by time: no more was heard than there was time for.
- `PlaySound` knows files, memory and resources. System names, and what is not
  there, sound as WolfOS's one chime, as does `MessageBeep`.
- `timeSetEvent` has 10 ms steps and says so; finer ones are refused.
- MIDI, mixers and joysticks: there are none, and the functions answer that.

## Evidence

- `cargo test -p wolfos-winpe`: forms, rates, files cut off at every byte, tones.
- `scripts/windows_sound_smoke.py` in `make protected-desktop-smoke`, with QEMU's
  HDA controller behind VT-d. The host's recording must hold, sample for sample: a
  loop at 24 kHz, two sounds at once with one at half volume, a file, a beep, and
  the first part of a sound that was cut off. What the program kept of the
  microphone must be what QEMU gave.

## Limits

- QEMU only; no physical sound device was tried.
- After `waveOutReset` up to 200 ms that the device already has still sound.
- The person alone sets the volume of the device; a program sets its own sounds'.
- No compressed formats, `mciSendString` or `mmio*`. DirectSound and WASAPI came with
  ADR-0555.
