# ADR-0505: Programs look like the desktop, and tell notices

## Context

The desktop has three themes, a text size and a switch for motion. A program's
window knew none of them, so the calculator stayed dark on a light desktop and
in high contrast. Nor could a program tell the person that something is done.

## Decision

- An event, LOOK, says the theme, the text size and whether things should keep
  still. A window hears it when it opens, unless all is as programs expect
  anyway, and after each change. No call asks for it, so none has to be
  repeated.
- Both SDKs turn it into a set of colours that can be read on each other
  (`Event::look` and `Look::colours`, `wolf_look`). WolfOS's calculator, picture
  viewer and `plot` use them. Programs that ignore the event run as before.
- `WIN_NOTICE` (37) tells the person one line of up to 96 bytes. It is shown and
  kept as the desktop's own are (ADR-0499), always after the window's title, so
  that no program can speak in the desktop's name. *Do not disturb* holds it back.
- Text that acts, such as an escape or a mark that turns the line around, is
  refused. Each of the four window places can be used for a notice once in five
  seconds; a new window in the same place does not begin anew.

## Evidence

- Host tests for the call, for what the windows hear, for the limit, and for
  the contrast of every pair of colours in every theme, at least 4.5 to 1 and
  15 to 1 in high contrast. The C SDK's test holds it to the same colours.
- `scripts/qemu_desktop_comfort_smoke.py` opens the calculator and `plot` on a
  light desktop and has `plot` send a notice.

## Limits

- A program sees the look only through a window; one in WolfTerminal has the
  terminal's colours.
- A program that sends a notice every five seconds fills the list of 24 in two
  minutes.
- The ground around a picture in `view` stays dark in every theme.
