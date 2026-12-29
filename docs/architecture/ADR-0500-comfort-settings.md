# ADR-0500: Slow keys, colours that can be told apart, and alerts

## Context

Sticky keys, the number-pad mouse, the magnifier, high contrast and the screen
reader were there (ADR-0458, ADR-0460). A person whose hands shake, who can't
tell red from green, or who does not hear or look at the status bar had
nothing yet.

## Decision

- *Slow keys*: a key counts once it was held for 300, 600 or 900 ms.
  *Bounce keys*: a key does not count again that soon after itself. Both are in
  `wolfos_model::comfort::Patience`, before sticky keys and all shortcuts.
- *Pointer colour*: white, black, yellow, green or pink, each with an edge far
  from its fill.
- *Colour filter*: for red-, green- and blue-blind eyes, or greys only. One 3x3
  matrix of whole numbers per filter is applied to each painted tile as it goes
  to the screen, magnifier and pointer included. What such an eye does not see
  of a colour is moved to what it sees (Machado, Oliveira and Fernandes, 2009).
  Greys stay as they are. Off, it costs nothing. Pictures taken of the
  screen keep the true colours.
- *Notices also* light up the screen's edge once for 0.75 s, make a sound of
  two notes, or both. Without a sound device the edge lights up instead. *Do
  not disturb* holds both back, but for what must not be missed.
- All are rows of WolfSettings and words of the `access` command, and are kept
  in `settings.conf`, which may now be 768 bytes long.

## Evidence

Host tests cover the key timing, that pairs of colours that look alike to such
an eye end up at least twice as far apart, that greys stay, the sound's notes
and that it has no clicks, and each alert with and without a device.

## Limits

- The filters were checked by calculation, not by people with such eyes.
- The sound was not heard on real hardware; QEMU evidence only.
