# ADR-0469: The mouse wheel

Status: accepted.

## Context

The desktop's router knew a wheel, but no device sent one: the PS/2 mouse
stayed in its three-byte mode, and what a USB pointer said of its wheel was
dropped. Lists, texts and pictures moved by keys only.

## Decision

- **PS/2.** The mouse is asked for 200, 100 and 80 reports a second, which
  one with a wheel answers by changing its name to 3; it then sends a fourth
  byte. Any other name leaves the three-byte mode. The rate is set back to
  100. As before, a mouse that refuses a command is not used.
- **USB.** The wheel of the report descriptor is used. HID counts away from
  the user, PS/2 towards; steps are positive towards the user everywhere
  above the drivers.
- **To the window under the pointer**, whichever the keyboard is on, and
  without a change of focus. In WolfFiles it moves through a file by three
  lines a step or through the list by one entry; in WolfEditor it shows other
  lines while the cursor stays, until the next key; in WolfSettings,
  WolfMonitor's processes and the launcher it moves the choice.
- **Programs** get a new event, `EV_WHEEL` (8), with the steps in the code
  field and the pointer's place. Steps still waiting are added up, so a wheel
  cannot fill a window's queue. In `view` it makes the picture larger or
  smaller. A program that does not know the event passes over it.
- **Bounded.** At most 32 steps count at once.

## Evidence

Host tests of the packet decoder, the queues, the editor, WolfFiles and the
desk. In QEMU the picture smoke turns a PS/2 wheel over `view` and compares
the pixels; the USB smoke chooses a launcher entry with a tablet's wheel.

## Limits

WolfTerminal keeps no lines that have left its window, so the wheel does
nothing there. Sideways wheels and the finer steps of some mice are not used.
Tried with QEMU's devices only.
