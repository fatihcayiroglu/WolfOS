# ADR-0628: Finding everything in one place, terminal tabs, and previews

- Status: accepted
- Date: 2026-12-31

## Context

The launcher found programs only; a setting was found in WolfSettings and a
file in WolfFiles. WolfTerminal had one shell, so whoever ran a program in it
could not type a command meanwhile. The taskbar told a window's name and not
what is in it.

## Decision

- **The launcher finds settings and files too**, once two letters are typed,
  after the programs: eight settings at most, and files and folders by their
  names, but none from the trash. A setting is shown in WolfSettings, a file
  where it lies; nothing is opened or started by being found.
- **WolfTerminal has up to four tabs**, each with its own shell, lines, folder
  and program. The one that shows is the desk's own; the others wait beside it
  and are exchanged with it, also for a moment when a program in one of them
  writes, asks for keys or ends. A program is served in the tab whose shell
  waits for it. A tab with a running program is not closed.
- **Two of them can stand beside each other** in the window. Each program is
  told the columns it really has.
- **Memory for a tab** (about 4.5 MB: a grid for the largest screen and 4096
  kept lines) is taken when it is first opened, not before, and used again. It
  is emptied for the next tab and the next person.
- **A picture of the window** stands above its button of the taskbar after the
  pointer rested there for 0.4 s. It is drawn like the task view's, only when
  the window changed, and the pointer goes through it. With the screen reader
  on there is none.

## Consequences

Ctrl-Shift-T opens a tab, Ctrl-Shift-W closes it, Ctrl-Tab goes on, and
Ctrl-Shift-D puts two beside each other. A program that wants those keys
itself does not get them while there are tabs.
