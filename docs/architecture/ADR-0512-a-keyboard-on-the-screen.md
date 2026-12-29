# ADR-0512: A keyboard on the screen

Status: accepted.

## Context

Touch screens work (ADR-0485), but a tablet, or a 2-in-1 whose keyboard was
taken off, had no way to write. Someone who can use a mouse but not a keyboard
had none either.

## Decision

- **It types keys, not letters.** `model/src/screen_keys.rs` knows where the keys
  are and which HID usage each one is. What is pressed goes through the same
  path as a USB keyboard's keys: layouts, dead keys, input methods, shortcuts
  and the screen reader's echo are the same. What a key shows is what the
  keyboard map says it types with Shift, AltGr and Caps Lock as they are, in all
  layouts and scripts.
- **One finger.** Shift, Ctrl, Alt and AltGr wait for the next key and stay when
  pressed twice, by the code of the sticky keys (ADR-0458). Put away, the
  keyboard lets go of everything it held.
- **It has its own place** above the taskbar, over all windows, and windows are
  laid out in what is left: a maximised one ends above it and is full again
  afterwards. The window that has the keyboard keeps it while keys are pressed.
- **By touch**, the default: it comes when a finger goes down where text is
  written (WolfTerminal, WolfEditor, a question of WolfFiles, a program's
  window), and goes with its Hide key or when a real keyboard is used. After
  that it stays away for a minute, so on a laptop with a touch screen it is not
  in the way. No guess is made about which keyboard is attached: firmware often
  tells of one that is not there. `access board on|off|auto` and WolfSettings
  choose; a mouse reaches it with `on`.
- **Caps Lock is one for all windows now.** Each window's map had its own, so
  the keys could not have shown it truly, and it was lost with a change of
  window.

## Evidence

- Unit tests: every key can be hit on screens from 480 pixels on, modifiers,
  letting go, when it comes and goes; labels against what keys type in all
  layouts; and on the desktop, typing, room for windows, hiding, a finger and a
  real keyboard, and all layouts drawn on five screens with the screen reader.
- `make desktop-usb-smoke`: a command typed on it with a USB tablet as the
  pointer in QEMU.

## Limits

**No touch screen was used**: QEMU has none, so the finger is tested on the host
only. A key held down does not repeat. A program that wants no text gets it
too. The screen turns by WolfSettings alone: sensors for its position are on
buses that have no driver here.
