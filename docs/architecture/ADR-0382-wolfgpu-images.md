# ADR-0382: WolfGPU images

## Context

ADR-0380 made each program window a WolfGPU surface its process owns. A
program could still bring pixels to the screen only inside a command list:
BITMAP and TEXTURE carry their pixels every time they are drawn, and
TEXTURE holds at most 16 x 16. A program that shows the same picture on
every frame, such as an icon, a sprite or a photo, had to send it again
each time, and could not show anything large from memory at all.

WolfGPU already modelled textures: owned, sized, counted against the
owner's quota and freed with the owner.

## Decision

1. **Images are WolfGPU textures.** A program creates an image of up to
   256 x 256 pixels, writes whole rows of it, and destroys it. Each image is
   a `wolfgpu::Kind::Texture` its process owns, so it counts against the
   same per-process quota as its window surfaces, and every write is a
   fenced WolfGPU submission on that image.
2. **Three calls** next to the window calls:
   - `IMAGE_CREATE(width << 16 | height)` (34): the image's handle; the
     image starts clear (all pixels 0, fully transparent).
   - `IMAGE_WRITE(handle, pixels, y << 16 | count)` (35): `count`
     0xAARRGGBB pixels from program memory, whole rows from row `y`, at most
     1,024 pixels (one list's 4 KiB) a call.
   - `IMAGE_DESTROY(handle)` (36).
   A handle that is not one of the caller's images is `EBADF`; a size, or
   rows that are not whole or do not fit, `EINVAL`; no free image `EMFILE`.
3. **One WolfGFX command.** `IMAGE` (opcode 15: id, source part, position)
   draws part of one of the drawing program's own images, source-over with
   each pixel's alpha, clipped like every other command. Before a list draws
   anything, every IMAGE in it must name an image of the drawing process
   and a part inside it; otherwise the whole list is refused, as with any
   other malformed list. Another process's handle is refused the same way
   as a handle that never existed, so a list cannot learn which images
   other programs have.
4. **Storage.** The desktop keeps four images of at most 256 x 256 among all
   programs, 1 MiB in one static buffer outside the boot stack. When a
   process ends, its images go back with its windows.
5. **SDKs and a program.** The Rust SDK has `Image` (made, filled and
   dropped) and `Gfx::image`; the C SDK has `wolf_image_create`,
   `wolf_image_write`, `wolf_image_destroy` and `gfx_image`. `gallery`, a
   Rust program, makes one 32 x 32 image and draws it three times a frame
   without sending its pixels again. The desktop session QEMU check runs it
   and reads the three discs and the background between them from a
   screendump.

## Consequences

- Pictures cost one write, then a 17-byte command each time they are drawn.
- Images live in CPU memory and are drawn by the software renderer. Nothing
  here programs a GPU, and none of this is hardware acceleration; a
  hardware WolfGPU backend would have to keep the same per-process
  ownership and checks.
- Four images among all programs is a small first limit. A larger store
  needs a frame allocator for images, which is later work.
