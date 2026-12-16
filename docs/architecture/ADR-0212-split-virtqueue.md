# ADR-0212: The driver side of a split virtqueue

Status: Proposed (draft PR; host tests only; no device, QEMU or physical
hardware evidence)

## Context

A virtio network driver (the next step after ADR-0211) moves every frame
through virtqueues: rings in memory that the driver and the device both
write. The device's side of that memory is not trusted. A device that
names a buffer it was never given, gives the same buffer back twice,
claims to have written more than a buffer holds, or moves its index past
the buffers it holds must not lead the driver to read or free the wrong
memory. The existing virtio code in the tree belongs to the virtio-gpu
work, which is owned elsewhere and not changed here.

## Decision

`kernel/src/virtqueue.rs` keeps the driver side of one split virtqueue,
laid out as `refs/linux-v6.12/uapi-virtio_ring.h` describes, little-endian
as `VIRTIO_F_VERSION_1` requires. No code is copied.

- A queue has a power-of-two size of at most 256. `Layout` packs the
  descriptor table, the available ring and the used ring, each with its
  event word, in the size `vring_size(num, 4)` gives. Creating a queue
  clears exactly those bytes.
- Every buffer is one descriptor: no chains, no indirect tables, so the
  device can never steer the driver along a pointer. The driver records
  each buffer it hands over and returns that record, never what the
  rings say about the buffer.
- `take` poisons the queue when the used index moves by more than the
  buffers held, when a used entry names a descriptor out of range or not
  held, or when the written length of a device-writable buffer is longer
  than the buffer. A poisoned queue takes and gives nothing more; the
  driver must reset the device. A buffer the device only reads reports
  nothing written, whatever the device put in the length.
- Ring memory is reached through a `Memory` trait, so the kernel driver
  can use volatile accesses and host tests plain bytes. A release fence
  comes before the available index is published, and an acquire fence
  after the used index is read.

## Evidence

- 12 host tests in `make test`, driving the queue with a model device
  that reads the rings from byte offsets alone: the layout against
  `vring_size` for every size, index wrap past 65535 at sizes 1, 4, 8 and
  256, out-of-order returns, a full queue, and each way a device can break
  the rules.
- 23 hand-made mutants: all 23 caught.
- Builds for `x86_64-unknown-none` without warnings.

## Not yet

- No virtio PCI transport, no network device and no QEMU run. The driver
  that uses this queue comes next, behind its own smoke.
- No event-index suppression and no packed rings: the driver notifies the
  device after each batch.
