# ADR-0499: Notices and quick settings

## Context

What the desktop told, such as a disk that came or a program that ended, stood
in the status bar for three seconds. Who looked away never saw it. The settings
changed most often were rows of a long list, and the status bar did not show
the network or the sound.

## Decision

- A panel at the upper right has eight quick settings and below them the last
  24 notices with their time. Left GUI+N opens it, or a press on the signs in
  the status bar. All of the notice chosen is shown at the panel's end.
- The quick settings are WolfSettings' own rows, drawn and changed by the same
  code, so the two can't differ.
- `wolfos_model::notices` keeps the list. The same notice told twice in a row is
  counted. Delete, or the secondary button, takes one off; *Clear all* takes
  all.
- The status bar's right end has signs for notices not seen yet, the network,
  the sound and the battery. One stands there only if the machine has that.
- *Do not disturb* keeps notices without showing or saying them. What must not
  be missed, such as a disk that failed, is shown all the same.
- Answers to what a person just did, such as "desktop 2 of 4", are not kept.
- The panel is a list like the others: all keys, the wheel, the screen reader
  and the magnifier work in it.

## Evidence

Host tests cover the list, the signs in every theme, that the panel's rows are
those of WolfSettings, its use by keys and by mouse, and its place at each
screen and text size.

## Limits

- Notices are not kept over a restart, and programs could not
  send any before ADR-0505.
- QEMU evidence only.
