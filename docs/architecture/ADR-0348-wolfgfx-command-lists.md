# ADR-0348: WolfGFX command lists and a software backend

## Context

Programs could not draw. The desktop had a software rasterizer for its
own windows (ADR-0328) and a compositor, but no interface a Ring 3
program could use without being handed pixels or pointers into kernel
memory. The roadmap asks for WolfOS's own graphics API, not Vulkan,
DirectX, OpenGL or Mesa, with a software reference backend first.

## Decision

- WolfGFX's first interface is a command list: a byte string of
  commands, each an opcode and its little-endian operands (CLEAR, RECT,
  LINE, TEXT, BITMAP, CLIP). A list is at most 4096 bytes and 256
  commands.
- `wolfgfx::check` walks the whole list before anything is drawn: an
  unknown opcode, a command cut short, TEXT that is not UTF-8 or a scale
  out of 1..4 refuses the list, and the surface is left untouched.
- `wolfgfx::run` is the software reference backend: straight ARGB,
  source-over blending for alpha below 255, an opaque surface, every
  write inside the clip and the surface, text in WolfOS's own glyphs
  (`terminal_render`). It reports the area it changed, so the compositor
  repaints only that.
- A list is data the kernel copies in and checks; it holds no pointers
  and names no memory, so the same list can later go to a WolfGPU
  hardware backend, which must give the same pixels.

## Consequences

Programs draw through a narrow, checked format (ADR-0349). Shaders,
textures, WolfIR and a hardware queue are not part of this step; the
virtio-gpu work stays a separate, disabled path.
