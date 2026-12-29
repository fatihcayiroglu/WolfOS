# ADR-0490: Four desktops

## Context

All windows shared one desktop. On a small screen they covered each other, and
the only way to put some aside was to minimise them one by one.

## Decision

- There are four desktops, one shown at a time. A window is on the one it was
  opened on. `wolfos_model::spaces` keeps which, whether it is minimised there,
  and which window had the keyboard when a desktop was left.
- Left GUI and Ctrl with Left or Right shows the desktop beside, with 1 to 4
  that one. With Shift the window that has the keyboard goes along.
- What is on another desktop is hidden, not stopped: its programs run on and it
  keeps its place and size. Windows come back as they were, the one on top too.
- The taskbar has a button for every open window. One that is on another desktop
  looks like a minimised one, and a press goes there.
- Alt-Tab goes through the windows of the desktop shown.
- A notice names the desktop at each change, which the screen reader says too.
  The status bar names it once there is more than the first in use.

## Evidence

Host tests cover the bookkeeping, and on the real desktop state that a desktop
looks the same, pixel for pixel, after going away and back.
`make desktop-session-smoke` goes to an empty desktop and back in QEMU and takes
a window along.

## Limits

- Both screens change together.
- Windows can't be dragged to another desktop, and there is no picture of all of
  them at once.
- The desktops are not kept over a restart, as open windows are not.
- QEMU evidence only.
