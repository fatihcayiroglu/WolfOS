# ADR-0418: WolfAudio HDA discovery and isolated PCM playback

## Decision

WolfOS needs a native sound stack. Start with the Intel High Definition
Audio controller protocol, not a host audio-server dependency. Separate
codec interpretation from the register transport and separate read-only
discovery from the isolated playback proof.

- The topology reader bounds all node ranges to 127 non-root node IDs
  with no overlapping groups/widgets, checks codec identity, accepts only
  read verbs, and propagates transport failures. Only direct single-entry
  pin/converter routes with 48 kHz signed 16-bit stereo PCM are reported.
  It does not guess mixer/selector routes or compressed formats.
- The discovery flavor selects a single supported bus-0 HDA controller,
  disables PCI bus mastering and legacy interrupts, uses a temporary
  supervisor-only uncached MMIO mapping, resets the controller and reads
  codec parameters through the immediate command registers with bounded
  waits and stale-response checks. It does not start streams or allocate
  device DMA buffers. It resets/unmaps the controller before continuing.
- The separate playback flavor requires exactly one codec and the QEMU
  output-only codec ID and direct route. It allocates three exclusive PMM
  pages: one two-entry cyclic buffer descriptor list and two PCM buffers.
  The descriptor builder checks alignment, address width and disjointness.
  The stream and codec are configured and read back before enabling bus
  mastering; no command-ring or position-buffer DMA is enabled. The
  deterministic PCM test signal is generated inside WolfOS.
- With interrupts disabled for this isolated BSP fixture, check the
  output stream position, FIFO/descriptor error bits and HDA wall clock
  for bounded progress. Stop, disable bus mastering and reset before
  wiping/returning the three frames. If any quiescence proof fails,
  quarantine those frames and fail the test. This synthetic-device proof
  is not a production DMA authorization, driver bind or IOMMU proof.

## Evidence and limitations

- Four topology tests and two PCM/BDL tests cover read-only verb bounds,
  malformed topology, unsupported formats/routes and descriptor geometry.
- Three Python host tests check the WAV evidence validator.
- QEMU 10.0.13 (q35) discovery fixtures: absent device, empty controller,
  Intel HDA with output codec, ICH9 with duplex and microphone codecs at
  nonzero addresses, and ambiguous controllers refused. All valid cases
  prove controller teardown and boot with no DMA enabled.
- Output-only QEMU fixture: host WAV capture verifies at least two full
  PCM ring cycles, with every active stereo frame exactly matching the
  guest's deterministic signal in order; unrelated or truncated audio
  fails. This is end-to-end emulated sound output, not merely a position
  counter test. Normal boot remains independent of HDA availability.
- `make wolfaudio-hda-smoke` runs both flavors and seven fixtures; P0
  includes this target. Default production kernel configuration does not
  enable either smoke feature.
- Pending: IOMMU-scoped HDA DMA and a real device ownership/interrupt
  lifecycle, asynchronous streams, mixer/volume, codec power and jack
  handling, non-direct graphs, actual capture/permission enforcement,
  user-space WolfAudio ABI, USB audio, and physical Intel/AMD/other audio
  hardware validation. No recorded microphone data or physical hardware
  compatibility is claimed.

Protocol reference: [Intel High Definition Audio
Specification](https://www.intel.la/content/dam/www/public/us/en/documents/product-specifications/high-definition-audio-specification.pdf).
