# ADR-0387: WolfGPU resources a hardware backend reaches by DMA

## Context

WolfGPU (ADR-0380) is the device-independent core every renderer goes
through: resources, their owners, a submission queue and timeline fences.
Today its one backend is the software renderer, which reaches pixels
through the kernel's own mappings.

A hardware backend reaches the same pixels by DMA, at I/O virtual addresses
its IOMMU domain translates. The memory behind a resource must then outlive
three things: the queued work that names it, its mapping in the IOMMU, and
the IOTLB entries that cached that mapping. Freeing it earlier lets the
device write into memory that already belongs to someone else.

WolfOS's graphics stack is its own: WolfGPU, WolfGFX, WolfIR, WolfShader and
WolfDisplay. Vulkan, OpenGL and DirectX are never its base. They may only
come later, as optional compatibility layers for outside programs.

## Decision

1. **`wolfos_model::wolfgpu_residency::Residency`** keeps each resource's
   DMA window: created only for a live resource of the asking process, only
   while the kernel reports the device isolated by an IOMMU, page rounded
   and never overlapping. A destroyed or revoked resource drains until the
   fence of its last submission, then waits for the kernel's unmap receipt
   for exactly its window. Only then may its IOVA range and its memory be
   reused (`holds`). A receipt out of order, or for another window, is
   refused. Five host tests, against `wolfgpu::Gpu`.
2. **The ledger grants nothing.** Whether a device may master the bus at
   all stays the driver binding gate's decision (`driver_security`). That
   gate keeps production DMA closed until a unit's isolation evidence is
   verified on the machine, and `native_binding_available` stays false.

## What blocks hardware acceleration

- **No GPU hardware here.** This work runs in a cloud container with QEMU.
  No physical GPU is reachable, so no hardware backend can be built or
  validated against one.
- **QEMU's GPUs offer no WolfOS-shaped acceleration.** virtio-gpu 2D has no
  drawing commands, only uploads and scanouts. Its 3D mode (virgl) carries
  OpenGL-derived command streams rendered by the host's OpenGL, which
  WolfOS does not take as a base, and this QEMU has no GL display anyway.
- **Real GPUs need their own drivers**, written from each vendor's
  published register and command-stream documentation and validated on
  that hardware: display engine, memory management, command submission,
  and a WolfIR-to-ISA compiler for its shader cores.

Until one of those exists, WolfGFX and WolfShader run in the software
renderer, and no hardware acceleration is claimed.
