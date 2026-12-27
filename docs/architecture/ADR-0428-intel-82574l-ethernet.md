# ADR-0428: Intel 82574L Ethernet, translated only

## Decision

- WolfOS drives a second kind of network device, Intel's 82574L gigabit
  controller (8086:10d3). `model/src/e1000e.rs` holds the driver over two
  small traits for registers and ring memory, so host tests run it against a
  model of the controller; no other e1000e-family part is admitted.
- The driver exists only behind a remapping unit. `e1000e_smoke.rs` runs
  through the shared translation proofs of ADR-0395 (VT-d) and ADR-0399
  (AMD-Vi); there is no flavor in which the controller masters the bus
  untranslated.
- 14 frames are mapped with least access: both descriptor rings read and
  write, ten receive pages write only, two transmit pages read only.
- What the controller writes is not trusted. A length outside a buffer or a
  frame in more than one buffer stops the driver; a damaged frame is dropped.
- Completions are polled, all interrupt causes are masked and INTx is off.
- The network session of ADR-0214, ADR-0386 and ADR-0392 moved out of the
  virtio driver into `net_session.rs`, over a `Nic` trait. The virtio-net
  proofs run the same session as before, with the same checks.
- `register_pages` may name four pages: BAR0's control, receive, transmit
  and filter registers.
- `scripts/vtd_driver_proof.py` now holds the VT-d checks the USB audio and
  Ethernet validators share.

## Evidence

`make e1000e-smoke` boots QEMU 8.2.2's `e1000e` once behind `intel-iommu` and
once behind `amd-iommu`. On each: DHCP with renewal and rebinding, ARP, pings,
24 UDP datagrams, a TCP echo of 3000 bytes, DNS with retry and timeout, then
the cable pulled and put back through QMP and the lease confirmed. The host
checks every packet in QEMU's capture and what its servers received. The unit
logs no fault during the session.

Received frames are then aimed at RAM outside the domain and at a page just
revoked. Neither changes; VT-d records a denied write for each, QEMU's AMD-Vi
drops it without a record. The driver goes on after the first, every mapping
is revoked and every frame returned.

## Limits

- A proof flavor. Normal boot admits no Ethernet controller; desktop programs
  have no sockets yet.
- QEMU only. Its model has no PHY timing, NVM faults or errata; no physical
  82574L was tried.
- One queue each way, no offloads, no jumbo frames, no interrupts.
