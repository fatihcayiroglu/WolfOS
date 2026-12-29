# ADR-0496: A light theme

## Context

The desktop was light on dark, or black and white in high contrast (ADR-0458).
In a bright room dark on light is easier to read, and which of the two were
used was passed around as one yes or no.

## Decision

- `wolfos_model::theme::Theme` is dark, light or strong. The bars, frames,
  menus, the task view and the windows' text have a set of colours for each.
  Dark is as it was, to the pixel.
- Light is chosen in WolfSettings under Colours or with `access theme light`. It
  applies at once and is kept in `settings.conf`. High contrast goes before it;
  switched off, the desktop is light again.
- Windows of text keep the 16 colours of a terminal. On paper the first is the
  paper and the last the ink. Since programs choose colours for a dark ground,
  any that is closer than 4.5:1 to what it is on is moved until it is not, as
  high contrast does at 7:1.

## Evidence

Host tests: every colour of the set, and every text on the bars, has 4.5:1 or
more; all pairs of a 6x6x6 cube reach it; the terminal's pixels; that choosing
dark, high contrast and light in turn gives each; and the settings file.
`qemu_desktop_writing_smoke.py` looks at the ground of the desktop in QEMU.

## Limits

- What programs draw in their own windows is theirs; since ADR-0505
  they can know the theme.
- It is not chosen by the time of day, and single colours can't be changed.
- QEMU evidence only.
