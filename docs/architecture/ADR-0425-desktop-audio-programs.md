# ADR-0425: Programs play and record on the desktop

## Decision

- `desktop_session::run` takes the audio device it puts behind the mixer.
  Normal boot passes `NoDevice`: every open is refused and nothing else
  changes. Only the sealed VT-d proof can make an HDA device, so its flavor
  (`wolfaudio-desktop`) runs the whole desktop inside that proof and tears
  the domain down after `halt`.
- The desktop feeds the device before it answers calls and at every clock
  interrupt while it sleeps. A desktop without a runnable program used to
  sleep until the next key.
- The mixer waits for the slowest program while the device holds more than
  32 ms; below that the others go on, and the gap is counted for the
  program that had nothing ready. A joining sound first gathers 21 ms. An
  output queue takes 42 ms, an input queue 170 ms.
- After the last sound the mixer writes 85 ms of silence before it closes
  the device. A device has read a sample before its codec has played it;
  stopping at once cut the end off (QEMU: up to 43 ms).
- `halt` closes the audio device, ends every program, waits up to 10 s for
  APs to hand theirs back, and only then reports that the desktop halted.
- One checked user copy still moves at most 256 bytes. The audio adapter
  splits larger blocks; before, every program write above 256 bytes failed.
- `sound` lists the streams; `sound PID 0-100|mute|unmute` changes one
  program. The C and Rust SDKs offer volume, queue, dry count, and blocking
  play, record and drain calls. `play` and `record` are written with them.
- The compositor copies window rows (`gfx_raster::blit`) instead of drawing
  each window as two textured triangles with a 128-bit division per pixel.
  That repaint stalled the desktop for up to 300 ms under TCG and starved
  the audio. The rasterizer stays the reference: 3000 random placements,
  clips and blends must give the same pixels, and the published checksums
  are unchanged.

## Evidence

`make wolfaudio-desktop-smoke` (QEMU 8.2.2, `intel-iommu`, two CPUs) types
the commands. The host's recording must hold, sample for sample: a 28800
frame solo tone; two programs mixed, the second changed to volume 50 while
it plays; and 1000 recorded frames played back by another program while a
second recording runs. Consent withdrawal ends that recording with its own
exit status. `halt` in the middle of a tone kills the program, stops DMA,
revokes 15 mappings and returns every frame. No lane may restart.

## Limitations

- QEMU only. Normal boot admits no audio device, and no physical
  controller, codec or latency has been tested.
- Programs reach the device through the desktop loop. If one step takes
  longer than about 85 ms, playback can still run dry; it is counted.
- One format: 48 kHz, 16 bit, stereo.
