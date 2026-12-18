# ADR-0213: Finding a modern virtio device's structures over PCI

Status: Proposed (draft PR; host tests only; no device, QEMU or physical
hardware evidence)

## Context

A virtio network driver needs to find, in the function's PCI
configuration space, where the device keeps its common configuration,
its queue notification area, its interrupt status byte and its
device-specific configuration. Those places come from vendor
capabilities that the device writes, so the driver must read them as
untrusted input: a list that loops, a capability that runs past the
configuration space, a structure that wraps past 4 GiB or is too short
for what the driver will read must be refused before any of it is
mapped. The virtio-gpu files keep their own reader; they are owned
elsewhere and are not changed here.

## Decision

`kernel/src/virtio_pci.rs` holds what a modern (non-legacy) virtio
driver decides before it touches the device. Every number comes from
`refs/linux-v6.12/uapi-virtio_pci.h`, `uapi-virtio_config.h`,
`uapi-virtio_ids.h`, `uapi-virtio_net.h`, `pci_regs.h`, `pci.c` and
`refs/qemu-v8.2.2/hw-pci-pci.h` and `virtio-net.c`. No code is copied.

- `inspect` accepts only vendor 0x1af4 with device ID 0x1040 plus the
  wanted virtio type, so a transitional (legacy) ID is refused. It walks
  the capability list from offset 0x34 with the low two bits of every
  pointer masked, as Linux does, refuses a non-zero pointer below 0x40
  and stops after 48 capabilities, the most that fit, so a loop is
  refused. For each of the common, notify, ISR and device structures the
  first capability of that type is used. A vendor capability shorter
  than 16 bytes (20 for notify), one past the end of configuration
  space, one naming BAR 6 or above, or a structure whose offset plus
  length wraps is refused. The common structure must cover the 56 bytes
  the driver uses, notify at least one 16-bit write, ISR one byte, and
  the device structure what the caller will read.
- As defensive policy, not a rule taken from the references: the common
  and device structures must start on a 4-byte boundary and notify on a
  2-byte one, matching the widest access the driver makes there, and no
  two of the four chosen structures may share bytes of one BAR. A
  notify multiplier of 0 is accepted; every queue then shares one
  address.
- `negotiate` accepts only offered features that are required or wanted,
  fails if a required one is missing, and refuses a device that offers
  `VIRTIO_F_ACCESS_PLATFORM`: this driver hands the device physical
  addresses, so a device that expects its DMA to go through an IOMMU is
  not driven.
- `notify_offset` multiplies a queue's notify offset by the capability's
  multiplier without overflow and checks the 16-bit write fits.
- The 12-byte `virtio_net_hdr_v1` goes out zeroed. A received header must
  carry no flag and no segmentation type, since no offload is
  negotiated. `num_buffers` is not checked: QEMU 8.2 writes it only when
  buffers are merged.

## Relation to the virtio-gpu reader

`kernel/src/virtio_gpu_pci_caps.rs` already walks the same list for
virtio-gpu only (device ID 0x1050, display class). It is stricter in two
ways: it refuses a pointer whose low bits are set rather than masking
them, and refuses a notify multiplier of 0. It is owned by the graphics
work and is not changed here. Folding it onto this module is left to
that work; until then the two readers stay separate and each keeps its
tests.

## What this does not decide

- The module is host-tested only and not linked into the kernel. It
  does not map BARs, check that a region fits its BAR's size, or touch a
  device; the driver that uses it must do both, and the BAR size check
  belongs there.
- Driving the device (status handshake, queue setup, interrupts) and any
  QEMU proof come in later changes. A QEMU proof will show only that the
  code works with QEMU's model of the device, not with physical
  hardware.
- Production DMA stays denied. Nothing here grants a driver a binding;
  `native_binding_available()` stays false.

## Evidence

- `make test` runs the 8 host tests.
- Mutation check by hand: 40 of 41 mutants fail the tests. The survivor
  raises the 48-capability limit; a looping list is still refused, only
  later, so the change is not observable.
