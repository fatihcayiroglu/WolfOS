# ADR-0324: Read-only EDID scale preview and graphics feature boundaries

## Context

The default kernel previously compiled graphics contracts only consumed by
explicit graphics or surface experiments. A compiler-warning audit counted
these alongside the normal boot path. Suppressing dead-code warnings would
hide the distinction without making any progress toward a working desktop.

The display scale policy was host-tested but had no live EDID caller. EDID
preferred mode is not proof of the active scanout or of hardware timing
support.

## Decision

- Compile mode, EDID, QXL, software-queue and desktop contracts with their
  actual consumers or host tests, rather than in unrelated boot builds.
  Preserve the existing surface features and host coverage.
- Extend the visible and forced-dead-code comparison to nine additional
  graphics/surface configurations. Check the same configurations on both
  exact commits. No new lint-allow attribute or compiler suppression.
- Copy the validated 128-byte GET_EDID base block while still owned by the
  guest. After the existing verified reset and resource cleanup, derive
  physical dimensions and a scale recommendation for the enabled actual
  GET_DISPLAY_INFO geometry. Use no assumed touch support or user override.
- Report the source, basis, measured density, panel class, scale and logical
  geometry. Independently recompute the policy from the recorded raw base
  block in the genuine QEMU EDID validator. Reject missing, reordered,
  duplicated or inconsistent evidence. A disabled or invalid scanout
  explicitly has no recommendation.
- Reject zero dimension measurements and avoid unchecked narrowing of the
  density or diagonal even for callers constructing Panel directly.

## Evidence and limits

The default build becomes smaller in scope; missing default diagnostics
are not equivalent to deleting or using every staged graphics function.
The expanded audit measures the remaining feature-specific debt separately.

This reports a proposed scale only: no mode writes, framebuffer changes,
compositor scaling, verified hardware timing, multi-monitor support or
physical hardware proof is added. The device still uses the existing
QEMU-only path. Raw EDID serial evidence is confined to that smoke feature.
Host mutation tests are not a substitute for running QEMU and the full P0
gate at the exact proposed revision.
