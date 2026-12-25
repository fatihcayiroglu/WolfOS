# ADR-0394: Storage and DMA safety, GPU backends, and what still needs hardware

## Context

The second package of 2026-12-25 asked for the remaining work of the first
five areas: IOMMU coverage of the storage drivers, their error handling,
the WolfGPU hardware backend architecture, and a re-audit of every
requirement that QEMU can check.

## Decision

### DMA safety on the way out (all four DMA proofs)

1. **Frames are kept unless the device is quiet.** The NVMe, AHCI, xHCI and
   virtio-net proofs gave their DMA frames back to the PMM even when
   clearing bus mastering could not be confirmed. They now return them only
   after `quiesce` succeeds; otherwise the frames stay allocated, because a
   device still mastering the bus may write them. The VT-d proof already
   worked this way.
2. **An AHCI command that neither completes nor errs stops the port.** On
   timeout the command engine is stopped (AHCI 1.3.1 10.4.1) so the HBA
   drops the command and its buffers before anything reuses them; the
   session's teardown resets the HBA. QEMU cannot make a command hang, so
   this path has not run.

### IOMMU coverage (audited)

3. `nvme-iommu-smoke` (VT-d, least-privilege mappings, faults on unmapped
   and revoked buffers with the source id, revocation evidence) and
   `qemu-amdvi-smoke` (AMD-Vi, stale translation shown and then denied after
   a sealed invalidation) pass on this branch. The AMD-Vi proof uses QEMU's
   EDU device, not a storage controller.
4. **AHCI behind VT-d is not done.** The VT-d proof's domain lifecycle
   (unit claim, root and context tables, pinned second-level tables, the
   isolation gate, queued invalidation and revocation) lives inside the
   NVMe proof, and the AHCI driver hands its device physical addresses
   from its own frames. Doing it right means moving that lifecycle into a
   module both drivers share and giving the AHCI driver an I/O-virtual
   address for each frame, not copying 900 lines; that is the next step.
   NVMe behind AMD-Vi is the same work on the AMD-Vi side. Production DMA
   stays off for every driver meanwhile.

### Storage errors and integrity (audited)

5. Covered in QEMU: AHCI out-of-range read refused with the port recovered;
   NVMe out-of-range read refused; WolfFS on NVMe across fourteen boots with
   power cut at chosen writes leaving exactly the old or the new state; WolfFS
   on SATA across three boots; every proof's disk image checked by the host
   byte for byte. Not covered: a device that stops answering (no QEMU
   control), media errors, and a controller reset during traffic.

### WolfGPU backends

6. **`wolfos_model::wolfgpu_backend::choose`** picks the backend for a
   submission: the first, in order of preference, that can do what is asked
   (draw, run WolfShader, a resource that large) and is allowed to. A
   backend that reaches memory by DMA is allowed only when the kernel
   reports its device isolated with revocation proven; otherwise the
   software renderer runs it. Three host tests.
7. **What QEMU offers.** VirtIO-GPU 2D (used: it shows CPU-drawn pixels and
   accelerates nothing); virgl (built on the host's OpenGL), Venus (Vulkan)
   and gfxstream (Vulkan/GLES) all make a host graphics API the base, which
   WolfOS's architecture rules out; bochs-display and ramfb have no
   acceleration. So no hardware acceleration path exists in QEMU that fits
   WolfGPU; a real GPU is needed.
8. **Open vendor documentation.** Intel publishes its graphics
   Programmer's Reference Manuals; AMD publishes its GPU ISA references and
   register headers through its open driver work; NVIDIA publishes open
   kernel-module sources but no full hardware reference. An Intel or AMD
   backend is therefore the first that can be written from documentation,
   on real hardware, behind the residency ledger (ADR-0387) and this policy.

## What still needs real hardware

- Any WolfGPU hardware backend (an Intel or AMD GPU and its documentation).
- Multi-monitor output on real monitors, EDID from real panels, real mode
  setting and refresh rates, true monitor unplug.
- NVMe, SATA and USB drives: real controllers, media errors, timeouts.
- USB keyboards, mice and storage on real xHCI controllers, and hubs.
- Ethernet on a real NIC, and any Wi-Fi.
- Intel VT-d and AMD-Vi on real chipsets, and interrupt remapping there.
- Every claim of hardware support: none is made until it has run there.
