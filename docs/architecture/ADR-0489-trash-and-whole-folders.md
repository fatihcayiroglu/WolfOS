# ADR-0489: A trash, and whole folders in WolfFiles

## Context

WolfFiles deleted a file for good at the second press of Delete. It could not
delete a folder with something in it, or copy a folder at all, and its search
saw only the folder shown.

## Decision

- Delete moves a file, or a folder with all that is in it, to the folder
  `.trash` of the same volume: one WolfFS transaction, so after a power cut it
  is in one place or the other. Z puts back what went there last.
- `.trash/.where` holds a line `NAME/ORIGIN` for each thing in the trash. It is
  written before the thing moves and is only a hint: a line about nothing is
  ignored, and what has no line is put back into the root. It holds 8 KiB; past
  that the oldest lines go.
- A name that is taken in the trash gets a number: `a 2.txt`.
- T shows the trash and goes back. There R puts a thing back where it was, in
  folders made again if they are gone; it replaces nothing. Delete deletes for
  good, E empties the trash. Both ask first, and nothing is made, renamed,
  edited or pasted in there.
- Shift-Delete deletes at once for good, as Delete did: still no folder that
  holds something.
- In WolfTerminal `trash` lists what is there and where it was, `trash NAME`
  moves, `trash back NAME` puts back and `trash empty` empties. `rm` is as
  before.
- C and V copy whole folders. That and emptying are many transactions, one at
  each turn of the desktop, so everything else goes on; the last row counts
  them. Escape stops. A copy that is stopped or fails is removed again.
- F3 finds names in the folder shown and all folders below it, shown with their
  paths after what is in the folder itself. The trash is searched only from inside.

## Evidence

Host tests cover the trash's list with any bytes in it, two things of one name,
places that are taken or gone, a list that is lost, stopping halfway, a full
disk while copying, and the shell's command on the real desktop state.
`make desktop-session-smoke` moves a file to the trash and empties it in QEMU.

## Limits

- The trash takes room until it is emptied; nothing empties it by itself.
- A power cut while a folder is copied leaves the part that was made, each file
  in it whole. One while the trash is emptied leaves the rest in the trash.
- What a program deletes with REMOVE does not go to the trash.
- A folder nested so deep that it does not fit one level lower can't go to the
  trash (ADR-0209 allows 8 names in a path).
- QEMU evidence only.
