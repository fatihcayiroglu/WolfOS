# ADR-0626: Paint what differs, and room for what is read

- Status: accepted
- Date: 2026-12-31

## Context

The land behind the windows, shadows and round edges (ADR-0620) made one
change of the desktop four to fifteen times as dear to paint as before. On a
slow machine a held key was repeated before its release was seen. WolfMonitor
was painted whole each second for a few digits. Text stood close to a
window's edge, and WolfTerminal's sixteen colours were the VGA's.

## Decision

- **Rows and columns of one colour are worked out once.** The sky and the
  ridges by columns, shadows by one quarter, round edges by their few rows.
  Colours are mixed two channels at a time. The last pixel is the same as
  before; tests compare both ways.
- **What is hidden damages nothing.** Bringing a window to the front paints
  only where others were over it. Hidden and covered parts are left out.
- **Sheets are opaque** where nothing is seen through them, so what is below
  is not painted first.
- **WolfMonitor redraws rows**, not pages: those that say something else.
- **A press goes through what is only shown.** The card and the outline that
  go with a window (ADR-0625) are never pressed.
- **Room.** Own windows have a margin, titles and the taskbar are higher, and
  WolfTerminal has a palette in which each colour can be read on its paper,
  light or dark.

## Consequences

`scripts` measure nothing here by themselves; what one change costs was
measured in QEMU without KVM and compared with `main` in the pull request.
Those figures compare two builds with each other. They say nothing of a
physical machine.
