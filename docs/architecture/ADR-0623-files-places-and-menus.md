# ADR-0623: WolfFiles' places, large signs, and menus about something

- Status: accepted
- Date: 2026-12-31

## Context

WolfFiles was a list that only letters did anything with. One had to know that
`X` cuts and `I` shows properties, there was no way back to the folder before,
and nothing answered the pointer's other button. The launcher showed only what
it opens with, and the rest had to be known by name.

## Decision

- **Places.** From 70 columns on, the root, its folders, the read-only system
  files and the trash stand at the left. A file let go on one is moved there.
  Narrower windows are as they were.
- **Ways.** Back, on and up, by the pointer or Alt with an arrow; sixteen
  folders are kept for each tab. A folder that is gone is taken out, as its id
  can be another's later. The path is a field: pressed, or with Ctrl+L, it is
  typed. A path leads only where the person's own volume does (ADR-0531).
- **Large signs**, with `G` or the button, chosen with all four arrows.
- **What an entry is like** stands beside the list from 104 columns on: kind,
  size, date if WolfFS has one, and the beginning of a text, read as the viewer
  reads it and held back by the same questions. The kernel decodes no pictures
  for this: that stays with programs in Ring 3, so there are no small pictures.
- **Order** by name, size, kind or date.
- **Menus about something.** The other button, the menu key or Shift+F10 shows
  what can be done with a file, a folder, WolfTerminal, WolfEditor, a window's
  bar, its button on the taskbar or the desktop. An entry does what its key
  does, through the same code, so every question and refusal stays. What cannot
  be done is not offered. It is the launcher's window with other rows, so there
  is one kind of menu, one set of keys and one way to read it aloud.
- **The launcher has kinds**: what it opens with, the programs that came with
  WolfOS and those installed in /apps; Left and Right go through them.

## Consequences

The taskbar's other button opens the task view only where there is no window's
button; on one its menu has "All windows".
