# ADR-0443: Larger program windows

## Context

Programs had two windows among them, each of at most 480x320 pixels, and could
keep pictures of 1 MiB in all in WolfGPU. That is too small for a picture or a
document on a 1920x1080 desktop.

## Decision

- A program window may have up to 1024x768 pixels (since ADR-0563 up to 1920x1080, if
  there is memory for it), and four may be open at
  once. Each still has a buffer and a surface of its own that no other process
  can reach.
- WolfGPU's picture pool takes sixteen of the largest pictures (256x256), 4 MiB,
  in up to 32 pictures, so a program can fill its largest window with a picture.
- One process may still hold everything the desktop offers programs, and no
  more; what it held is given back when it ends.
- On a small screen a window is kept inside the work area as before, and the
  program is told the size it got.

## Evidence

Host tests open every slot, refuse one more, maximise a window on an 800x600 and
a 1920x1080 desktop and check the bounds of the pool. The desktop's windows and
pixels are checked in QEMU as part of `make desktop-session-smoke`.

## Limits

The buffers are part of the kernel's memory whether windows are open or not:
about 28 MiB more than before.
