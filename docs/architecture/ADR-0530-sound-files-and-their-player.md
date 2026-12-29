# ADR-0530: Sound files and their player

## Context

`play` (ADR-0425) plays WAV files of one kind, from a terminal and without a
window. Sound files people have are mostly MP3 and FLAC, at 44.1 kHz, while
WolfAudio takes 48 kHz.

## Decision

- `model/src/flac.rs` reads FLAC (RFC 9639): one or two channels, 4 to 24
  bits, every kind of block. Both sums of a block are checked; a damaged block
  is left out.
- `model/src/mp3.rs` reads MPEG-1, 2 and 2.5 Layer III, with joint stereo of
  both kinds, short and mixed windows and what encoders say of the samples they
  added. A frame that is damaged is silent. The Huffman codes are the standard's,
  as a tree in `mp3_codes.bin`; they and the filter's shape were made of the
  numbers in minimp3, which is in the public domain (CC0). No code is from there.
- `model/src/sound_file.rs` reads both and WAV (8 to 32 bits, or floating
  point) in one way, goes to any sample, reads titles, and changes the rate with
  a filter of 32 zero crossings a side. At 48 kHz nothing is changed.
- `media FILE|FOLDER` plays them in a window: stop and go on, next and before,
  a line for the place, loudness, repeat, and the folder's files, by pointer, by
  keyboard and for the screen reader. WolfFiles opens sounds with it. `play`
  stays for the terminal.
- All of them are `forbid(unsafe_code)`, allocate nothing, and run in the
  program, outside the kernel: a harmful file can only end the player.

## Evidence

Host tests: FLAC files written by libFLAC give back every sample; MP3 files
written by LAME (44.1 kHz stereo, 48 kHz with changing rate, 22.05 kHz mono)
are within 1.5 of 32768 of what mpg123 makes of them; reading on from any place
gives what reading from the front gives; tones changed from seven rates to 48
kHz are within 4 of 32768 of the true ones; hundreds of damaged files.
`qemu_desktop_media_smoke.py`, in `make desktop-session-smoke`, compares what
QEMU's sound device was given with the files.

## Limits

- Files up to 4 MiB, as for every program: about four minutes of MP3 at 128
  kbit/s, and far less of FLAC.
- No more than two channels. No AAC, Vorbis or Opus, no video.
- The mixed windows, and stereo kept as a direction, are read as the standard
  says, but no encoder at hand writes them: they were not compared.
- A short silence is between two files.
- QEMU only. No physical sound device was tested.
