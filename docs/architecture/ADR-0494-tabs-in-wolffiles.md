# ADR-0494: Tabs in WolfFiles

## Context

WolfFiles showed one folder. Moving things between two meant going back and
forth, and each time the place in the list was lost.

## Decision

- Ctrl+T opens a tab at the folder shown, Ctrl+W closes the one shown, Ctrl+Tab
  goes to the next and with Shift to the one before. There are at most eight,
  and the last one stays.
- Each keeps its folder, place in the list, search and order. Marks, questions
  and an open file end when another tab is shown. What X or C took is the same
  for all of them.
- With several, a row above the path has their names, the one shown in brackets.
  A press shows a tab, and an entry let go on one is moved to its folder. One
  tab alone takes no row.
- A tab is of a folder's id, which WolfFS gives again. When a folder is removed
  or replaced, its tabs go to the root at once, so none shows another's folder.

## Evidence

Host tests cover what each tab keeps, moving between them by keys and mouse,
removed folders whose id is used again, and narrow windows.
`make desktop-session-smoke` opens a file in each of two tabs in QEMU.

## Limits

- Tabs can't be reordered or taken out of the window, and are not kept over a
  restart.
- QEMU evidence only.
