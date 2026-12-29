# ADR-0498: The light of a laptop's own screen

Status: accepted.

## Context

WolfOS dims and darkens an unused screen by what it paints (ADR-0487). On a
laptop most of a screen's power goes into the light behind it, which shone on
as before, and nobody could choose how bright it is.

## Decision

- **The firmware sets it.** `panel_light` in the model looks in the firmware's
  tables for a screen with levels (`_BCL`) and a program that sets one
  (`_BCM`). Only a level from that list is ever set. A screen of an adapter that
  is not on the PCI bus is not taken. After three failures in a row it is left
  alone.
- **One exception to ADR-0478**, which runs no program that sets anything.
  What such a program may reach is the same as before.
- **Chosen** by `brightness 60`, `up`, `down` and `auto`, in WolfSettings, or
  with a laptop's own keys, which its embedded controller tells of. It is kept
  in `settings.conf`. `auto` is the level the firmware had set.
- **It follows the screen**: half as bright when that is dimmed, the lowest
  level when it is dark or the lid is closed, and back when somebody is there.
  After a sleep it is set anew.
- **What can't be put back is not touched.** Where the firmware does not say
  which level there is, nothing is set before the user has chosen one. A level
  of 0 may be no light at all and is only used for a dark screen.

## Evidence

- Unit tests with the laptop's table and with one of screens that are not
  there, have no levels, or say one they do not have (`scripts/acpi/*.asl`).
- `make desktop-sensors-smoke` with the normal ISO: the table's screen tells
  the host each level it is given; what was chosen, dimmed, dark, lit again and
  dark under a closed lid came in that order and nothing else.

## Limits

- No real laptop was tried. On many of them `_BCM` leaves the work to the
  graphics driver, or a register of the adapter sets the light; then nothing
  changes, and WolfOS does not know.
- The keys were tested in software only: QEMU has no embedded controller.
- One screen. No light of a keyboard, and none that follows the room.
