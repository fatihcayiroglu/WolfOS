# ADR-0566: Qt 5 programs in WolfLinux

## Context

After GTK 3 (ADR-0563), Qt is the other half of what Linux programs with windows are made
of. Its files have names of up to 45 bytes and lie nine folders deep, so they had no place
on WolfFS before ADR-0564.

## Decision

- **Qt's programs, libraries and plugins run unchanged**, as Ubuntu 24.04 published them:
  Qt 5.15 with its own Wayland plugin, on the Wayland server WolfLinux has. Nothing of Qt is
  part of WolfOS; the check downloads the packages, compares them by SHA-256 and puts them on
  its disk.
- **A thread may ask for its place in the order of threads.** `sched_get_priority_min` and
  `_max`, `sched_setscheduler`, `sched_getscheduler`, `sched_setparam` and `sched_getparam`
  answer as Linux does somebody who is not root: the common order and level 0 are allowed,
  the real-time ones are refused. Qt starts its slower threads that way, among them the one
  that lists folders.
- The scripts that make GTK's folder and Qt's from packages share one part.

## Evidence

- `make desktop-qt-smoke`: in QEMU, on one processor and on two. In Qt's own example of an
  editor a text is typed and saved by Qt's dialog, which lists the folder; SpeedCrunch finds a
  sum, and it is in the history it writes at its end. What the programs complain of is known
  word by word.
- `tests/linux/check.c` asks for the order of threads on Linux itself and in WolfOS.
- Also seen by eye: Qt's gallery of controls.

## Limits

- No OpenGL, so nothing that draws by it (Qt Quick without its software renderer, KDE's
  effects). No tray, no drag and drop, no printing.
- Qt 6 was not tried.
- Composed letters (dead keys) need `libx11-data`, which the check does not have.
- QEMU evidence only.
