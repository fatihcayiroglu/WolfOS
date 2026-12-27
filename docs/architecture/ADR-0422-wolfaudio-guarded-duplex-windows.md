# ADR-0422: Guarded duplex PCM windows in the sealed HDA proof

## Decision

Keep the production desktop backend unadmitted. Extend only the existing
QEMU VT-d/AMD-Vi service-to-HDA proof (ADR-0421). Its two-page half-duplex
cyclic adapter could stop after a ring wrap, resulting in a repeated
fragment or a buffered tail. Replace the shared service BDL with disjoint
input and output BDLs, each describing four payload pages and two guard
pages. The older two-page raw DMA, fault and mixed-output proofs remain
unchanged and run before the new adapter.

The domain now leases 15 distinct pages: eight device-read-only (two
BDLs, four output payload pages, two zero output guards), seven
device-write-only (four input payload pages, two input discard guards,
one existing deliberate revocation target). No device-readable capture
page or device-writable playback/BDL page is introduced. The previously
revoked page is never used by a service descriptor. The same sealed
IOMMU mapping, fault checks, invalidations and teardown reclaim all 15
leases. BDL encoding rejects duplicates, table/data aliases, invalid
alignment, out-of-range addresses and more than 256 descriptors.

Each direction can be opened independently by the service, but retains
one owner per direction. It stages a fixed 16 KiB (4096 stereo frames,
about 85.3 ms at 48 kHz) payload via bounded calls. Each lane is polled
independently. An output lane fills its guard with silence; an input
lane discards guard data. No CPU access to the running lane's DMA pages
or descriptor table occurs. Stop in the second guard page and verify
stopped position is still in the guard before exposing input or wiping
output. The 24 MHz cursor must not regress, misalign, leave the ring,
exceed a 200 ms deadline or miss a poll by 32 ms. A failure stops both
engines where possible, poisons the backend generation, and defers
memory reclamation to the proof's established shutdown/quarantine path.
The cursor models the known QEMU proof, not undocumented hardware
prefetch behavior.

Microphone consent revocation stops and purges only the input lane;
a separately mapped output lane can continue. Regrant creates a fresh
handle and does not expose old samples. Failed input copy is
nonconsuming and full/running output applies backpressure. Close stops
a lane before it wipes its own payload, guards and BDL.

## Acceptance

- Host unit tests cover BDL alias/count checks and guard observation,
  WALCLK rollover, missed polling, invalid cursor, timeout and stop
  before/after guard. The host trace validator requires two engines,
  guarded completion, active capture revoke while output continues,
  a fresh handle, a muted second window and all 15 mappings reclaimed.
- QEMU verifies both input and output RUN and progress, all four actual
  input pages (silence or a deterministic nonmusical fixture), exact
  service copies with consent, an actual active revoke and peer RUN.
- The host PCM validator preserves the previous minimum 4096 exact
  mixed playback frames and additionally requires **exactly all 4096**
  uniquely identified, 50%-gain service frames in order, without
  duplication, missing samples or unexplained nonzero trailing samples.
  A second muted window must not add nonzero samples.

The final local gate passed all four QEMU 8.2.2 source/remapper
combinations; patterned output contained 12714/12820 original mixed
frames and exactly 4096 service frames under VT-d/AMD-Vi respectively.
All five PCM unit tests, all four host validator tests and both 32 KiB
stack checks passed (largest frames 25240/25352 bytes). The two
translated release builds emitted the same inherited Cargo
curve25519-dalek 4.1.3 future-incompatibility notice observed on main
with the same nightly; no new compiler diagnostics were emitted.

## Limitations

This is finite full-duplex PCM, not a continuous application audio
queue: both 16 KiB payloads are staged while the lane is stopped, and
guard time is intentionally silent/discarded between windows. There is
no gapless long-lived DMA period ownership, simultaneous competing
application mixer, USB isochronous transfer, real microphone permission
validation on a physical system, or production device admission.
A guest-side position proof cannot undo samples already emitted after
a stalled poll, so timeout is fail-closed and the host independently
checks the finite window for replay. Real hardware requires a separately
verified DMA/interrupt/lifecycle design.
