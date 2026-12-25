# ADR-0389: WolfGPU graphics memory pool

## Context

ADR-0382 gave programs WolfGPU images, stored as four fixed slots of
256 x 256 pixels among all programs. A 1 x 1 icon then took a whole slot,
and a fifth image was refused while most of the memory sat empty.

Memory behind a WolfGPU resource must not be reused while the device may
still write it. WolfGPU (ADR-0380) already keeps a destroyed resource
retiring until the fence of its last submission; the memory behind it has
to wait for the same moment.

## Decision

1. **`wolfos_model::wolfgpu_memory::Memory`** is one pool counted in
   units. A resource takes a first-fit range rounded up to the pool's
   alignment, named by its raw WolfGPU handle. One handle holds at most one
   range. A destroyed resource's range turns retiring; `reclaim` frees it
   only when the caller's check says WolfGPU released that handle, and then
   joins it to its free neighbours. A split that would need more blocks than
   the table holds is refused, never silently lost. Four host tests, one of
   them against `wolfgpu::Gpu` fences.
2. **`Gpu::released(handle)`** says whether WolfGPU has let go of a
   resource: neither live nor waiting for a fence.
3. **The desktop's images use the pool.** Up to 16 images among all
   programs share `IMAGE_POOL` pixels, the memory the four slots had
   (1 MiB). Each side is still at most 256 pixels, so the call ABI and the
   SDKs do not change. An image that does not fit is refused with the same
   `EMFILE` as before, and a refused image holds nothing in WolfGPU. The
   pool's ledger lives beside its pixels in the desktop's static buffers
   and is reset when the desktop opens, which keeps the desktop's stack
   frame under its 32 KiB limit.

This supersedes point 4 (storage) of ADR-0382.

## Not done, and why

- **No compaction.** Moving a live range needs every queued submission
  that names it finished and its users told; free neighbours join, which
  is enough for 16 images.
- **Hardware queues.** The submission queue and fences of ADR-0380 are
  the command queue every backend uses. The software renderer finishes
  each submission at once. A hardware queue, its doorbells and its
  interrupts need a real GPU and its documentation (ADR-0387).
