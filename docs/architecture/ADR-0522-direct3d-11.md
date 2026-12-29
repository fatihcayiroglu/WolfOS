# ADR-0522: Windows programs draw with Direct3D 11

## Context

Most Windows programs with pictures of their own, games among them, draw with
Direct3D 11 and hand the result to a window through DXGI. WolfBridge had neither.
WolfOS has no Direct3D and does not get one: this is a personality of WolfBridge.

## Decision

- **WolfDX draws in the program itself, on the processor.** `user/wolfdx` is a
  plain library without any right or call: it reads the shaders as Microsoft's
  compiler writes them (DXBC, models 4.0 to 5.0), and does what the pipeline does
  with them. A shader is interpreted, never made into code, and can reach only the
  memory it was given. What a program breaks, it breaks for itself.
- **`d3d11.dll` and `dxgi.dll`** are part of `win`, as the other libraries. The
  picture of a swap chain goes to the window by the way of all GDI pictures. The
  kernel and the desktop have nothing new for it.
- **It says what it is**: the adapter's name is WolfDX, marked as software, and its
  level is 10_0. A program that needs more gets no device, not a device that draws
  wrongly. What is there beyond that level (compute shaders on buffers) is said by
  `CheckFeatureSupport`.
- What is missing is refused where it is made: hull and domain shaders, deferred
  contexts, shared resources, more than one sample, a screen for one program alone.
- **Programs may take 1022 pages**, just under 4 MiB, in three page tables.
  `win` had reached the 510 of ADR-0462. A launch still checks and audits every
  entry of every table.

## Evidence

- `cargo test -p wolfos-wolfdx`: block compression against pictures of another
  decoder, every format, shaders of a published compiler, seams, clipping, depth,
  stencil, blending, several targets, geometry, stream output, compute groups; and
  damaged shaders, which are refused or run without reaching anything else.
- Launch host tests with the largest program, in three tables.
- `solid.exe` in `make desktop-windows-smoke`: devices, identities, compute, levels
  of a picture, two textured boxes with perspective and depth, blending and cutting,
  counted and read back pixel by pixel, shown, resized, let go. The host sees the
  pixels on the screen, turns the box by a key and closes it.

## Limits

- It is slow: about 0.4 s for a picture of 400×300 under QEMU without KVM. A
  way to WolfGPU, where there is one, is left for later.
- No Direct3D 9 or 12, D3DCompile or Direct2D; no tessellation or multisampling.
- No published game or program was tried yet.
