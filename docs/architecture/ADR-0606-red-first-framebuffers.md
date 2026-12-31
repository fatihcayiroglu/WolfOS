# ADR-0606: Framebuffers with red in the low byte

Status: accepted.

## Context

The desktop composes 0x00RRGGBB pixels and wrote them to the boot framebuffer as
they are, so it refused every framebuffer whose shifts were not red 16, green 8,
blue 0 (`WOLFOS_DESKTOP_UNAVAILABLE reason=pixel_format`). UEFI also defines the
red-green-blue-reserved order (`PixelRedGreenBlueReserved8BitPerColor`), which some
GOP implementations use; on such a machine the desktop did not start.

## Decision

- `wolfos_model::pixel_order` names the two 32-bit orders by Limine's shifts and
  places a composed pixel in each. Any other layout is still refused.
- A screen's `Frame` carries its order. Every write of composed pixels to a screen
  (`Frame::copy`, turned or not) and the stop screen go through it. Adapters the
  kernel sets up itself (Bochs, ATI) are blue-first, as before.
- The log says which order the desktop draws in: `WOLFOS_DESKTOP_PIXELS order=`.

## Evidence

- Model tests: each colour lands where its shift says, in both orders, and every
  other layout is refused.
- QEMU (blue-first only): the desktop session, the screens (sizes up to
  7680x4320, two screens, turned screens, pixel by pixel) and the stop screen still
  pass.
- No machine or emulator at hand gives a red-first framebuffer, so the red-first
  path has run only in the model's tests.

## Limits

- 24-bit and 16-bit framebuffers are still refused.
