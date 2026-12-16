# ADR-0214: A QEMU proof of the virtio-net path

Status: Proposed (draft PR; QEMU proof flavor only; no physical hardware
evidence)

## Context

ADR-0211 (packets), ADR-0212 (virtqueue) and ADR-0213 (virtio PCI
capabilities) are host-tested only. Nothing yet shows they move a frame
through a device. A QEMU proof does that against QEMU's model of a
virtio network card. It cannot show that any physical network card works.

## Decision

The `virtio-net-smoke` feature builds a kernel whose BSP, after the APs
park and with interrupts disabled, runs `kernel/src/virtio_net_smoke.rs`:

- It finds the single Ethernet function on bus 0 and requires
  `virtio_pci::inspect` to accept it as a modern virtio-net device. All
  four structures must sit in one memory BAR, each inside one of the
  BAR's first 16 pages; only the pages they occupy are mapped, uncached,
  through `ioapic_probe::map_device_page`. The BAR's size is not probed
  (that needs writes to the BAR register); QEMU places the structures in
  four pages of a 16 KiB BAR.
- It resets the device and waits for status 0, sets ACKNOWLEDGE and
  DRIVER, accepts only `VIRTIO_F_VERSION_1` and `VIRTIO_NET_F_MAC`, and
  refuses a device that offers `VIRTIO_F_ACCESS_PLATFORM`. It sets
  FEATURES_OK and stops unless the device keeps it.
- Receive queue 0 and transmit queue 1 are `virtqueue::Queue`s of 8
  entries, each ring in its own kernel frame. Each queue must report a
  maximum of at least 8 and be disabled after reset. The MAC is read
  until the configuration generation is unchanged around it.
- After DRIVER_OK, all 8 receive buffers are posted. The kernel sends an
  ARP request for QEMU's gateway 10.0.2.2, then 4 pings, then 20 UDP
  datagrams to 10.0.2.2:47011 one at a time and 4 more without waiting.
  QEMU's user network answers the ARP and the pings itself and forwards
  UDP to the host's loopback (`refs/libslirp-v4.7.0`). Every received
  frame's buffer goes back to the device before the frame is handled.
  Frames other than ping replies go through `net::Host`, which answers
  ARP and ping for 10.0.2.15.
- Whatever happens, the device is reset (so it stops using the rings),
  bus mastering is cleared, every page is unmapped and every frame
  returned.
- `ioapic_probe::live_mapper` now builds the BSP's mapper for the I/O
  APIC probe and this proof alike, replacing one of the inline copies.

`scripts/qemu_virtio_net_smoke.py` runs QEMU with
`virtio-net-pci,disable-legacy=on`, user networking with IPv6 off, a UDP
echo server on 127.0.0.1:47011 that answers `ECHO:` and the datagram, and
`filter-dump` writing every frame of the network to a pcap file. It
accepts the run only if the kernel's lines are right and, independently,
the capture holds exactly the number of frames the kernel says it sent
and received, the guest's frames are the ARP request, four echo requests
and 24 datagrams in order with valid IPv4, ICMP and UDP checksums, all
answers reached the guest, and the echo server received the 24
datagrams in order.

## What this does not decide

- This is a proof flavor. The device reads and writes kernel frames by
  physical address with no IOMMU domain, so production DMA stays denied
  and `native_binding_available()` stays false.
- No interrupts: completions are polled. MSI-X, multiple queue pairs,
  offloads and buffer merging are not used.
- Nothing here is evidence for any physical network card.

## Evidence

- `make test` runs the validator's 10 unit tests, including bad
  checksums, missing answers, wrong order and count mismatches.
- The `virtio-net-smoke` and `nvme-driver-smoke` kernels build with the
  same warnings as before.
- The QEMU run itself happens in CI; the run is cited in the pull
  request once it finishes.
