# ADR-0359: 3D in WolfGFX, WolfIR fragment programs and WolfShader

## Context

WolfGFX (ADR-0348) draws 2D command lists with a software reference
backend. The roadmap asks for WolfOS's own graphics stack, never built on
Vulkan, DirectX, OpenGL, Mesa, Wine or Proton: a graphics and shader IR
(WolfIR), its compiler (WolfShader), and basic 3D with textures,
transforms, a depth buffer and shader execution, with the software
backend as the reference any hardware backend must match.

## Decision

- Seven WolfGFX commands: DEPTH (7), TRIANGLE (8), TEXTURE (9),
  SHADER (10), MATRIX (11), VIEW (12) and TRIANGLE3D (13). The whole list
  is still checked before the first pixel changes; a SHADER's program is
  checked by WolfIR as part of that.
- Triangles are filled at pixel centres with colour, depth and texture
  coordinates mixed by barycentric weights, in integers only (the kernel
  uses no floating point). TRIANGLE3D transforms its vertices by a 3x4
  16.16 matrix and projects them through VIEW; a triangle with a vertex
  nearer than z = 1 is skipped, not clipped.
- With DEPTH on, a pixel is drawn only if nearer than what the list
  drew there. The depth buffer belongs to the desktop, is as large as
  the largest program window, and holds one list's depths at a time.
- WolfIR (`kernel/src/wolfir.rs`) is straight-line code: at most 64
  four-byte instructions over eight integer registers, the fragment's
  inputs (colour, alpha, u, v, x, y, z) and four textures of up to 16x16;
  it ends with OUT and has no jumps, so every run ends. `check` refuses
  anything else; `run` cannot fail.
- WolfShader (`user/sdk/rust/wolfshader.rs`, the Rust SDK's `shader`)
  compiles a readable form, a statement a line, into WolfIR, naming the
  line of any mistake. A contract test checks that what it makes, the
  kernel's check takes and runs as written. C programs build lists with
  `gfx_depth`, `gfx_triangle`, `gfx_texture`, `gfx_shader`, `gfx_matrix`
  and `gfx_view`.
- A list's work is bounded: covered pixels, times the shader's length
  plus one, may not pass 16 million; further triangles are skipped and
  counted, so no program can hold the desktop for long.
- `cube` (user/apps/cube.rs) turns a textured cube with depth and a
  WolfIR shader; the desktop session smoke runs it and checks its lit
  faces in a screendump.

## Consequences

Programs can draw basic 3D with nothing but WolfOS's own stack. WolfGPU
(device discovery, resources, hardware command queues), a VirtIO-GPU
backend and multi-monitor WolfDisplay are not part of this change: a
hardware backend must produce the same pixels as this reference and is
enabled only when its DMA isolation is proven. Perspective-correct
texturing, clipping against the near plane and blending in triangles are
later steps.
