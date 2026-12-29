# ADR-0504: Title bars, the launcher, and what the pointer is on

## Context

A title bar showed only text and boxed buttons, the maximise button looked the
same on a window that already filled its screen, and nothing told which button
a press would reach before it was made.

## Decision

- A title bar begins with its application's own sign, the one the taskbar and
  the launcher use, wherever four letters of the title fit beside it.
- On a maximised window the button shows two windows: a press brings the size
  before back.
- The button the pointer is on lights up, in a title bar and on the taskbar.
  Closing is red. `Desk::light` works it out after each event, and only the
  bars whose button changed are drawn again.
- Boxes around the title bar's buttons remain in high contrast, where an edge
  tells more than a shade; there the lit button is in inverse colours.
- The launcher's heading has the wolf's head and a line in the accent's
  colour, and another line parts the applications from restart and power off.
- `taskbar::accent` is the one accent for all three themes.

## Evidence

- Host tests in every theme: the title keeps its letters beside the sign, a
  narrow bar leaves the sign out, only the button meant changes, its contrast
  is at least 45 of 100 (70 in high contrast), and the lit button goes out
  when the pointer leaves.

## Limits

- There is no light with a touch screen, which has no pointer that rests.
- The signs have 8 points a side and are smoothed at larger scales, not drawn
  again with more detail.
