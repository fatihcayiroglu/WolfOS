# ADR-0502: The launcher finds programs by name

## Context

The launcher had the desktop's five applications, *Restart* and *Power off*.
The programs that came with WolfOS and those installed in `/apps` could only be
started by typing `run` in WolfTerminal, by who knew their names.

## Decision

- What is typed while the launcher is open looks for a name: among its own
  entries, the programs that came with WolfOS and the `.elf` files in `/apps`.
  Capitals don't matter, in any alphabet, as in WolfFiles' search.
- The first found is chosen, so Left GUI, a few letters and Enter start it. Up,
  Down and the pointer choose another. Escape first takes back what was typed.
- Without anything typed the menu is as before.
- A program starts as `run NAME &` would, with the same checks. WolfTerminal is
  shown for what it writes; its window, if it has one, opens above.
- The list is read each time the launcher opens, up to 64 programs, and is kept
  in static memory.
- WolfTerminal, closed and opened again, still knows the programs that came
  with WolfOS. Until now `run` had none there.

## Evidence

Host tests cover the search, its bounds, and starting a built-in program and a
file by keyboard.

## Limits

- Files other than programs are not found here; WolfFiles does that.
- QEMU evidence only.
