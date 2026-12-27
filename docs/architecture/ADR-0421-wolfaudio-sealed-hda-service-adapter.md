# ADR-0421: Seal-backed WolfAudio service-to-HDA adapter

## Decision

Exercise the desktop PCM service's real Backend boundary with the HDA
controller inside the existing sealed VT-d and AMD-Vi driver proofs.
The adapter is compiled only with the translated-audio smoke. There
is no new PCI admission, bus-master enable, DMA mapping, or production
device selection. The ordinary desktop continues to use NoDevice.

Reuse the existing six exclusively leased frames and access rights:
one device-read-only BDL, two device-read-only playback pages, and
three device-write-only input pages, one deliberately revoked by the
existing fault proof. Run the adapter after the bypass/revocation
probes; only the two still-mapped input pages may enter its BDL.
Both proof owners continue to check for unexpected IOMMU faults
before revoking the remaining leases and reclaiming the frames.

The adapter is exclusively half duplex because it shares one BDL.
It stages exactly 8192 bytes of output through bounded 1024-byte or
smaller service calls and starts a burst only once staged; a partial
burst is discarded on close. It does not access an active DMA buffer.
Poll outside the service calls for position changes and a cyclic
wrap, checking RUN, errors, range and a 200 ms wall-clock deadline.
On a proven stop, return capture data via peek/consume; refuse writes
while a playback burst is full or running. On close, stop the active
stream before wiping its pages and the BDL. A stop or setup failure
poisons the backend, advances its generation and stops offering
the device without touching potentially active frames. The containing
proof retains responsibility for reset, DMA revocation and quarantine.

## Evidence

A kernel-owned user-copy fixture calls the same Service used by the
desktop. It verifies default-denied capture, independent PID ownership,
half-duplex exclusion, bounded backpressure, copy fault nonconsumption,
the actual output bytes after 50% volume, and input bytes copied from
two complete hardware DMA pages. It revokes microphone consent with
RUN active, reads back a stopped stream, checks zeroed pages and BDL,
requires denial of the old handle, then regrants with a fresh handle
that cannot see any previous capture. The fixture never opens a
physical microphone; only QEMU silence and deterministic host PCM.

The host trace validator requires this additional proof before
the unchanged isolation and teardown evidence. It independently
recognizes a later 50%-gain segment in the host ALSA raw output
while preserving the original minimum 4096 exact mixed output
frames and rejecting unexplained nonzero samples. At least 1024
contiguous exact service output frames must reach the host.
QEMU 8.2.2 local checks passed both sources under both remappers.
The final targeted gate recorded 12544/12722 mixed frames and
1692/1489 service frames for VT-d/AMD-Vi respectively. The desktop
CPL3 consent smoke and all three 32 KiB stack checks also passed.
The normal, translated VT-d, and translated AMD-Vi release builds
have no new compiler diagnostics relative to identical main builds;
Cargo on the local nightly reports the same inherited future-
incompatibility notice for curve25519-dalek 4.1.3 in each.

## Limitations

- 2048 playback frames means **submitted** frames, not exactly
  2048 host-delivered frames: the QEMU cyclic ring can replay a
  fragment or leave a host-buffered tail when stopped. This adapter
  does not claim gapless, precisely-once, or continuous playback.
- The service fixture runs in the kernel, not directly from CPL3.
  The separate normal desktop smoke validates the real CPL3 ABI
  and denies unadmitted hardware access, not live audio DMA.
- Sustained audio needs an independently admitted lifetime-managed
  DMA engine, separate directional rings, producer/consumer period
  ownership, interrupts or scheduler-driven polling, and hotplug
  and reset handling with fallible teardown. No production DMA was
  enabled. USB Audio class isochronous transfers and physical
  controller/codec validation are distinct unfinished work.
