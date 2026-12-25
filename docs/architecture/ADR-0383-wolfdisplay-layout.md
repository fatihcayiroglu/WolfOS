# ADR-0383: WolfDisplay layout

## Context

`display_multi_connector` (model library) decides which proven mode each
connector runs, and says that extended and mirrored layouts were left for a
later stage. A desktop on more than one output also needs to know where
each output sits, where the pointer may go, and where windows end up when
an output goes away.

## Decision

`model/src/display_layout.rs` is that stage, as a pure model with no I/O:

1. **Extended.** One desktop across every output. A new output joins at
   the right of the others, top-aligned against the rightmost one. An
   output can be moved anywhere that neither overlaps another output nor
   leaves any output unreachable: every output must share a stretch of
   edge with the rest, so a corner alone does not join two outputs.
   Detaching an output moves the outputs to its right left by its width;
   if that would strand one, the outputs are laid out left to right again.
2. **Mirrored.** Every output shows the same desktop, as large as the
   smallest output on each side, from its top-left corner.
3. **Primary output.** The first attached output, until another is chosen;
   when it goes away, the lowest remaining connector.
4. **Pointer.** A move that would end between outputs stops at the nearest
   point of the output it started on, so the pointer never gets lost in a
   gap between outputs of different sizes.
5. **Windows.** A window keeps its place while at least 24 pixels of its
   top edge lie on one output; otherwise it moves to the primary output's
   top-left corner, so its title bar can always be grabbed.
6. **Bounds.** At most 16 outputs (VirtIO-GPU's scanout limit), sides up to
   16,384 pixels, and a desktop that fits `i32` coordinates. Every change
   raises a generation, so anything cached about the layout is checked
   again.

## Consequences

- Twelve host tests cover joining, moving, detaching, mirroring, the
  pointer and window placement.
- The desktop still runs on one framebuffer. QEMU 8.2 in this environment,
  with no display backend, reports a second VirtIO-GPU scanout but keeps it
  disabled, so a second output cannot be shown and checked here yet. Using
  this layout on real outputs needs a scanout per output and the
  compositor drawing the whole desktop; multi-monitor support is not done
  until that runs, first in an emulator that enables a second head and
  then on real hardware.
