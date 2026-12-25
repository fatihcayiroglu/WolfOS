# ADR-0380: WolfGPU's core and WolfGFX raster modes

## Context

WolfGFX (ADR-0348, ADR-0359) draws checked command lists with a software
reference renderer. Two things were missing before a hardware backend can
join it:

- WolfGPU had no device-independent core. Nothing tracked which process
  owns a GPU resource, when the device is done with it, or when its memory
  may be reused. A hardware queue needs exactly those rules; the software
  renderer should follow them too, so both backends are checked the same
  way.
- The 3D path skipped any triangle with a vertex behind the eye, mixed
  texture coordinates in screen space (so textures bend in perspective),
  and could not draw translucent triangles. ADR-0359 named all three as
  later steps.

## Decision

1. `wolfos_model::wolfgpu` (pure, host-tested) is WolfGPU's core:
   - a fixed table of resources (surfaces and textures, 4 bytes a pixel,
     sides 1 to 4096), each owned by one process, with a per-process byte
     quota;
   - handles of slot and generation. A stale handle, another process's
     handle and a destroyed resource are all `Unknown`, so a process learns
     nothing about resources that are not its own. A slot whose generation
     runs out is never reused;
   - an in-order submission queue with timeline fences. A submission names
     the resources it writes, each live and the submitter's. The device
     must complete the oldest fence first; any other completion is refused
     and changes nothing;
   - destruction that waits for the device: a destroyed resource with
     outstanding work stays reserved, counted against its owner and
     unusable until its last fence completes. Process exit revokes every
     resource the same way;
   - `run_now` for backends that finish before they return: submit, do the
     work, complete, with no earlier work outstanding.
2. The desktop's program windows are WolfGPU surfaces. Creating a window
   creates a surface its process owns; each list drawn on it is a fenced
   submission the software renderer finishes at once; closing the window
   or ending the process gives the surface back. A list that fails its
   check is refused before anything is queued. A refused surface reaches
   the program as `Full` or `Desk`.
3. WolfGFX gains RASTER (opcode 14), whose flags hold for the rest of the
   list. With no RASTER, or flags 0, a list draws exactly as before:
   - `RASTER_CLIP` (1) cuts a TRIANGLE3D at z = 1 in view space and draws
     the part in front, up to two triangles. Only a triangle wholly nearer
     than z = 1 is skipped. The cut point's colour, alpha and texture
     coordinates are mixed in view space;
   - `RASTER_PERSPECTIVE` (2) weights each TRIANGLE3D vertex by 2^48 / z,
     so colour, texture coordinates and depth are correct for perspective.
     The weights are exact integers, so a flat attribute stays exactly
     flat. 2D triangles keep weight 1 and draw as before;
   - `RASTER_BLEND` (4) draws triangles source-over with their vertices'
     interpolated alpha. Blended pixels are depth-tested but leave the
     depth buffer unchanged, so they never hide what is drawn behind them
     later.
   The Rust SDK (`Gfx::raster`, `RASTER_*`) and the C SDK (`gfx_raster`,
   `GFX_RASTER_*`) build it, and `cube` turns its cube with clipping and
   perspective on.

## Consequences

- A hardware backend plugs into the same table and queue. It must report
  completions in order, and it can never free or reuse memory the device
  may still write.
- Existing programs and lists draw as they did. The cube's checks now keep
  their shape in perspective; the desktop session smoke's colour checks
  still hold, because every lit colour is still a texel times a face's
  exact brightness.
- Host tests: 13 for the WolfGPU core, 6 for the raster modes (including a
  measured perspective case: the floor's texture coordinate at one row is
  about 96, where screen-space mixing gives about 180), and one for the
  desktop's surfaces.
- Not part of this change: a hardware queue, GPU memory beyond window
  surfaces, textures as WolfGPU resources, and WolfDisplay output layout.
  Production DMA for any GPU stays disabled until its isolation is proven.
