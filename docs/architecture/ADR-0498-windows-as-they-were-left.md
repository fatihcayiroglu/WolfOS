# ADR-0498: Windows as they were left

## Context

After every start the desktop had the same two windows in the same places,
however a person had arranged their work.

## Decision

- WolfSettings has a row *Windows at start*: *As ever*, or *As left*. It is off
  at first, so nothing is written that nobody asked for.
- `wolfos_model::arrangement` writes a line for each of the desktop's own
  windows that is open: screen, desktop, place, size, which part of the screen
  it fills, whether it is minimised, and WolfEditor's file. The lines go from
  the lowest window to the topmost. They are in `desktops.conf`.
- They are written when the machine is switched off or restarted, and once the
  windows have stood still for three seconds, so that a power cut loses little.
  What is already on the disk is not written again.
- At the start each window is opened, sized and placed from its line. A screen
  that is gone, a desktop there is no more or a place outside is replaced by
  the nearest there is, by the same rules as when a screen is taken away. A
  line that no window could have is left out.

## Evidence

A host test on the real desktop arranges five windows on two screens and two
desktops and compares every place, size and state after they are opened again;
with one screen less; and with damaged lines. Others cover each kind of line.

## Limits

- Programs are not started again: what they did can't be kept for them.
- An unsaved text is not kept, WolfFiles opens at its first folder, and
  WolfTerminal begins anew.
- QEMU evidence only.
