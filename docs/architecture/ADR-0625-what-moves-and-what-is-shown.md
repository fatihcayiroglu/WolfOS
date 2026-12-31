# ADR-0625: What moves, what the task view shows, and the keys

- Status: accepted
- Date: 2026-12-31

## Context

A window that was opened or put aside sent four lines across the screen
(ADR-0501), and another desktop was there at once. The task view made all
pictures equally small, so a small window beside a large one could not be read
and stood in the middle of nothing. The status bar told the same three keys
for ever, and the taskbar had the five applications whether wanted or not.

## Decision

- **A card with the window's sign** goes from its button to its place, or back.
  The window itself is drawn once the card is there; it has its place, the
  keyboard and the pointer from the beginning, so nothing waits for it.
- **Another desktop comes in from its side.** Windows are only drawn aside;
  where they stand does not change, for anybody who asks.
- **It depends on the machine.** Where something is on its way depends on the
  time alone (160 ms). Where fewer than four places are seen in it, twice one
  after the other, there are only outlines, then nothing, until the desktop
  starts again. "Movement" in WolfSettings turns all of it off.
- **The task view** gives each window a cell as wide as its picture, and makes
  only those pictures smaller that are higher than their row has room for.
- **The keys** are a menu of their own (Left GUI with F1, or "Keys" in the
  launcher): each entry does what it says. The status bar names it until it
  was opened once.
- **The taskbar** keeps an application's button while it is closed, or does
  not: its menu has "Take off the taskbar".

## Consequences

The desktop is drawn by the processor; WolfGPU moves what is ready (ADR-0466).
So what is behind a sheet can show through it, but is not blurred: that would
need every pixel under it, again at each change, which the tiles that are drawn
on several processors do not have.
