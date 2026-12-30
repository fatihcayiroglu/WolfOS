# ADR-0558: Linux programs open windows

Status: accepted.

## Context

WolfLinux (ADR-0541) ran programs of the terminal only. A Linux program with a window
asks a display server for it, over a Unix socket and by one of two languages: X11 or
Wayland. Wayland is the smaller one and what current programs speak first. It hands
pictures over in memory both sides see, whose file is sent over the socket.

## Decision

- **The server is in the program's own process.** `connect` to `/tmp/wayland-0` reaches
  `user/linuxabi/src/wayland`, and not another program. It has no rights a WolfOS
  program lacks: its windows, keys, pointer and clipboard are WolfOS's own calls. The
  kernel gives nothing new.
- **The protocol is pure and takes nothing for granted.** `wayland/` forbids unsafe code
  and knows WolfOS only as the trait `Desk`. A wrong request ends the connection with
  Wayland's error, as the protocol asks.
- **What there is:** surfaces with parts of their own, that turn and scale their buffers;
  windows and menus; the pointer, the keyboard and text on the clipboard. A
  frame is announced once the last one was shown, and only what changed is drawn.
- **The keyboard map is learned.** Wayland gives a program key numbers and a map from them
  to letters. WolfOS tells what a key typed, not its whole layout, so the map begins
  as US and is sent again when a key typed something else.
- **WolfOS draws the frame.** A program that asks is told so (`xdg-decoration`). One that
  draws its own keeps it, inside WolfOS's.
- **Memory with a number** (`memfd_create`, its seals, and `MAP_SHARED` of it) and files
  sent over a socket (`SCM_RIGHTS`) are there for all programs, within one process.

## Evidence

- `cargo test -p wolfos-linuxabi wayland`: a client against the server, on a desk that is
  not there: windows, parts, menus, resizing, keys, the clipboard, wrong requests and
  random ones.
- `tests/linux/check.c` and `net.c` ask for shared memory and sent files, on Linux itself
  and in WolfOS.
- `make desktop-linux-smoke`, on one processor and on two: `window` speaks Wayland itself
  and is typed in, clicked in three surfaces, copies, pastes and is closed; Weston's
  `simple-shm`, as Ubuntu publishes it, draws picture after picture. The screen is
  looked at.
- By hand, once, in QEMU: Weston's clickdot, flower, smoke, stacking, eventdemo, cliptest,
  resizor, transformed, simple-damage and dnd, which draw with the published Cairo and
  Pango, open, draw and end with 0. `stacking` follows a null pointer of its own when its menu is asked for
  before the pointer was ever in it.

## Limits

- QEMU only. No X11, no OpenGL or Vulkan surfaces.
- Four windows for all programs, of 64x48 to 1024x768, and since ADR-0563 as large as
  1920x1080 if there is memory for it; programs are told of one screen of that size and
  not of its scale.
- A menu ends where its window does. Moving or resizing by a frame the program drew does
  nothing; WolfOS's own frame does both.
- No drag and drop, touch, or text input with an input method.
- Each process has its own server: files and shared memory do not go from one process to
  another, so a program that draws in a second process does not show it.
