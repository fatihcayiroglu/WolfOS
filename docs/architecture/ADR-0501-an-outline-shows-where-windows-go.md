# ADR-0501: An outline shows where windows go

## Context

A window that was minimised was gone at once, and one that was maximised or
put to a half had jumped. Nothing showed where to. Moving the window's own
pixels for that would repaint a large part of the screen many times, which a
machine without a graphics driver can't do at 4K.

## Decision

- An outline three units thick goes from the window to its taskbar button, or
  back, or from where it stood to the part it fills. It takes 0.16 s.
- It is made of the four strips that already show where a dragged window
  would go, so a step repaints eight thin areas at any resolution.
- Where it is depends on the time alone (`wolfos_model::motion`): a slow
  machine shows fewer places and ends at the same time. The window itself is
  in its new place from the start, so nothing waits for the outline.
- Only one window's change is shown. Another desktop's windows, a dragged
  window and the task view have none.
- *Motion* in WolfSettings, `access motion off` and `motion=0` in
  `settings.conf` turn it off. Nothing else on the desktop moves by itself.
- The compositor no longer repaints where a hidden window is moved or resized.

## Evidence

Host tests follow the outline tick by tick, and check that the screen is the
same afterwards and that there is none when it is off.

## Limits

- QEMU evidence only.
