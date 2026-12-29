# ADR-0492: Several entries at once in WolfFiles

## Context

WolfFiles did everything to one entry at a time. Ten files had to be deleted,
moved or copied one by one.

## Decision

- Entries can be marked. Space marks the chosen one and goes on, Shift with the
  arrows, Home, End and Page marks all on the way, Ctrl+A all, Escape none. With
  the mouse Ctrl marks one, Shift all up to there. A star shows a mark, and the
  screen reader says it.
- Delete, X, C, V, R and a carry by mouse are then about all that is marked.
  Delete asks with their number. Z puts back what went to the trash together.
- They are done one after another, each in its own transaction, a few at a time
  between the desktop's other work and not faster than the disk. The last row
  says how far it is, and Escape stops it.
- What can't be done, as a name is taken, is left out and stays marked, so that
  it can go elsewhere. The end says how many and why the first. A full or failed
  disk stops the rest.
- An entry is remembered by its slot in the volume, which is its own through a
  move. Every removal, move and replacement in WolfFiles, by whichever program,
  takes the mark away, so what gets the slot next is never touched.
- Only what the list shows is marked. Marks go with another folder or search.
- What is in a marked folder goes along with it, not a second time.
- Entries of the read-only archive can't be marked. Rename, properties and
  opening stay about the chosen one.

## Evidence

Host tests cover marking, each action, partial failure, stopping, slots used
again meanwhile, and searches with a folder and its contents.
`make desktop-session-smoke` deletes two files together in QEMU and puts them
back.

## Limits

- A power cut in between leaves some of them done; each is whole.
- Several files of the archive can't be copied at once.
- QEMU evidence only.
