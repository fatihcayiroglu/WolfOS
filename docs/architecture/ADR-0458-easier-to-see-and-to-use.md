# ADR-0458: Easier to see and to use

## Context

Text could be made larger (ADR-0432, ADR-0455), but grey on dark blue stayed
grey on dark blue, the pointer was as small as ever, and a shortcut such as
Alt+Tab or Ctrl+Shift+S needed two or three keys held at once.

## Decision

`ease` in the model holds three choices, off unless the user makes them:

- **High contrast.** Bars, frames and the desktop are black and white, and a
  window or a taskbar button is told by its edge or its light title, not by a
  shade. In text windows a character closer than 7:1 to its background (WCAG
  2's highest level) moves towards white or black until it is not, so red
  stays red. What programs draw is theirs.
- **Sticky keys.** Ctrl, Shift, Alt or AltGr let go alone goes with the next
  key; pressed twice it stays until it is pressed again. Held with a key it is
  as ever. The status bar names what waits. Left GUI is not among them: its
  tap opens the launcher. The keys are translated once, before any window or
  shortcut sees them.
- **Pointer** of 100, 150 or 200 %, drawn from its outline at every scale.

They are in WolfSettings and as `access contrast|sticky|pointer`, apply at once
and are kept in `settings.conf`.

## Evidence

Host tests: every colour on every ground of a 6x6x6 cube reaches 7:1 or the
best that black and white reach; all 279,936 sequences of seven presses and
releases of two modifiers and a letter leave no key down; the terminal's
pixels in high contrast. On QEMU `qemu_desktop_writing_smoke.py` writes a
file's name with Shift let go first, and looks at the ground and the pointer.

## Limits

No screen reader, magnifier, slow keys or other input than keyboard and
mouse. A mouse press does not end a waiting key. Nobody who depends on these
has tried them.
