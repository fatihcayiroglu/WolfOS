# ADR-0419: WolfAudio remapped input/output and bounded PCM mixing

## Decision

Extend ADR-0418's native HDA proof without granting a production DMA
binding or exposing a microphone interface to applications. The duplex
proof reuses the existing sealed VT-d and AMD-Vi domain implementations
(ADR-0395, ADR-0399); it does not implement a second remapper.

- Each audio build flavor is exclusive. AMD-Vi alone includes its earlier
  EDU proof. Discovery and untranslated playback remain separate.
- The translated driver accepts only the known QEMU HDA controllers and
  the synthetic direct duplex codec without hardware mixer (0x1af40021).
  It checks register/codec geometry, uses immediate commands, configures
  the first input and first output streams for 48 kHz signed stereo PCM16,
  reads format, separate stream IDs and pin settings back, and uses no command-ring,
  position-buffer or interrupt DMA.
- Six exclusive PMM pages are mapped at I/O addresses above 256 GiB.
  The two-entry descriptor table and two output pages are device-read-only;
  the input, alternate input, and scratch sample pages are device-write-only.
  The descriptor table is reused only when both streams have stopped. The
  shared proof authorizes their mappings only through sealed unit
  invalidation/completion and validates the ledger/table permissions.
- Capture replaces a distinct 0xee marker in each sample page. Each of
  three valid captures (initial, alternate before revocation, after
  bypass attempt) must validate both entire pages: 6144 stereo frames.
  The expected source is either all-zero PCM or the exact non-musical
  repeating host test signal including both channels and phase. The host
  selects which source must be received, so silence cannot satisfy the
  signal fixture. Both pages must agree on phase and source, and the
  two normal captures and the post-fault capture must agree on source.
- The shared canary and revoked-IOVA probes deliberately ask the capture
  stream to write outside the domain and at a revoked address. A valid
  capture after the bypass proves recovery. VT-d must report a write
  fault with the exact device requester and address. AMD-Vi uses the
  shared sealed invalidation, untouched canary and revoked-page proof;
  QEMU 8.2.2 does not expose those faults in the event log.
- Stop both streams before changing descriptors; stop input before examining buffers.
  Disable bus mastering and reset before invalidating and detaching the
  domain. Only the existing shared shutdown/reclamation gate may reclaim
  pages; sample pages are wiped. Unproven device/unit quiescence keeps
  the pages quarantined and reports failure.
- A separate native fixed-point stereo PCM mixer accepts at most eight
  sources, per-stream and master Q8 gain 0..256 (0 mute, 256 unity),
  sums in a wide accumulator and saturates only at the end. It allocates
  nothing and does not grant access to audio devices or capture. The
  isolated output proof and remapped output proof both mix two distinct
  synthetic sources with gains 192, 96 and master 224. The independently
  computed host reference must match the actual mixed stereo stream bit
  for bit. The remapped pattern fixture records the output through an ALSA
  file/null sink; no physical sound card is opened.

## Verification

- QEMU 8.2.2: VT-d and AMD-Vi, each with silent and nonzero PCM fixtures;
  all four passed. The nonzero source and sink are ALSA file/null fixtures, not a
  microphone/speaker, and cannot access a real card. VT-d and AMD-Vi
  respectively produced 12798 and 12716 contiguous bit-exact mixed
  stereo output frames in one run. The byte-exact samples,
  denied writes and recovery, remapper shutdown, frame reclamation and
  PMM audit are checked.
- QEMU 8.2.2: all prior seven HDA tests pass with mixed playback output,
  including 9379 contiguous matching mixed stereo frames in one run.
- Rust and Python host tests exercise gain, mute, channel separation,
  saturation and invalid gain/count, complete-capture validation and
  refusal of missing/incorrect trace or isolation evidence.
- QEMU 10.0.13 also ran VT-d input successfully; its AMD-Vi fixture fails
  earlier at the pre-existing IVRS IOAPIC-source requirement. The older
  CI-matched QEMU proof passed without weakening that requirement.
- `make wolfaudio-hda-iommu-smoke` runs the two capture build flavors and
  all four fixtures. `make wolfaudio-hda-smoke` retains the previous
  discovery and mixer-output tests. Both are P0 gates.

## Remaining limits

Real microphone and physical HDA hardware are not validated. This is
isolated emulator DMA, not a production bind or proof of physical cache
coherence, interrupt delivery or hotplug. The native mixer is used by the
proof but is not exposed to desktop apps yet; stream scheduling, volume UI,
permission-checked Ring3 audio API, device ownership, asynchronous
concurrent input/output, real codec routing/amp/power handling, USB audio and
physical device acceptance remain open.
