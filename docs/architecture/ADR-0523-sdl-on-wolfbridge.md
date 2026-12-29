# ADR-0523: A published game library runs on WolfBridge

## Context

ADR-0522 was tried only with a program of our own. SDL is what many published
games stand on: its `SDL2.dll` asks for a screen, input, sound and devices, and
brings its own Direct3D 11 shaders, made by Microsoft's compiler.

## Decision

- **`SDL2.dll` 2.30.11 as its project published it is a test program**, checked by
  SHA-256 as the others and run only inside WolfOS.
- **What it asks for and WolfOS has** is there: the screen and its one mode, joined
  input of a program's threads.
- **What WolfOS gives programs none of is said to be missing**, in
  `user/win/src/devices.rs`: `setupapi.dll` lists no devices; there is no raw input,
  gamma ramp, colour profile, OpenGL format or see-through window; the battery's
  state is unknown; a program cannot keep the machine awake. Nothing answers that it
  did what it did not do.

## Evidence

- `play.exe` in `make desktop-windows-smoke`, on one and two processors: SDL picks
  its Direct3D 11 renderer; rectangles, a line, a scaled picture, one drawn on
  before and turned, and blending are read back pixel by pixel and seen on the
  host's screen; an arrow key and a click move a square; closing ends it.
- `make protected-desktop-smoke`: the host hears a tone SDL played, sample by sample.

## Limits

- QEMU only. No published game was tried yet.
- No game controllers and no mouse without a pointer: SDL is told that there is no
  raw input. Sound goes through winmm.
