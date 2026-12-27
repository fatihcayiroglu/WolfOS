# ADR-0427: USB audio's DMA behind VT-d and AMD-Vi

## Decision

- The whole USB audio proof (ADR-0426) also runs with the xHCI controller
  behind a sealed remapping domain, through the shared translation proofs of
  ADR-0395 and ADR-0399. `xhci_iommu_smoke.rs` is all they need from it.
- The xHCI driver tells a frame's physical address from the address the
  device uses (`Frames::dma`). Without a unit the two are equal; no other
  xHCI flavor changes.
- 42 frames are mapped, each with the least access its role needs: 26 the
  controller may only read (rings, contexts it is given, playback packets),
  8 it may only write (events, the microphone's and feedback's packets, the
  probes' targets) and 8 both (output contexts, endpoint 0's buffers).
- The proof polls. MSI-X stays off and unmapped, as interrupts are remapped
  to nothing while the domain lives; a driver path that wants an interrupt
  is refused instead of touching an unmapped page.
- `register_pages` may name three pages: registers, runtime and doorbells.
  The driver checks the capability registers against them before it writes.
- After the sound, a control read is aimed at RAM outside the domain and at
  a page just revoked. A controller may never complete such a transfer: the
  driver stops or resets endpoint 0, moves its dequeue pointer and goes on.

## Evidence

`make usb-audio-iommu-smoke` runs four machines on QEMU 8.2.2: the UAC1
speaker and the UAC2 headset, each on `intel-iommu` and `amd-iommu`. Every
check of ADR-0426 applies unchanged, sample for sample, with the unplug and
the plug. The unit logs no fault during the sound. The canary and the
revoked page stay untouched; VT-d records each write with the controller's
id, while QEMU's AMD-Vi drops it without a record. All mappings are revoked,
the unit is shut down and every frame returned.

## Limits

- Still a proof flavor. A normal boot admits no USB audio device: a
  production binding needs interrupts through the remapping unit, a driver
  that never waits, and a machine to try it on.
- QEMU only. No physical remapping unit, controller or device was tried.
