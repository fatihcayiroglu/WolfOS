# ADR-0491: The mouse inside windows

## Context

The mouse moved windows, pressed buttons of frames, taskbar and menu, and
reached programs. Inside WolfFiles, WolfEditor, WolfSettings and WolfMonitor a
press only gave them the keyboard, and everything else needed keys.

## Decision

- WolfFiles: a press chooses the entry under it, two open it, and two on the
  path go a folder up or close the file shown. An entry held and let go on a
  folder, or on the path for the one above, is moved there in one transaction.
  The last row says beforehand where it would go. Where something has that name
  already, in the trash and in the read-only archive nothing is moved.
- WolfEditor: a press puts the cursor there, held it selects, with Shift too,
  and two select a word. Held above or below the text, it goes on by a line at
  each movement.
- WolfSettings: a press chooses a row, and on the chosen one changes it as Right
  does; the secondary button as Left does.
- WolfMonitor: a press on the heading turns the page, on a process chooses it.
  Ending one still needs a key.
- Two presses are one double click in the same row within half a second. A
  third is a first again.
- WolfFiles' list stays where it is as long as what is chosen is in view.
  Before, it moved so that this was in the last row, which would have taken
  entries away from under the pointer.
- No press answers a question. While one is asked or a name is typed WolfFiles
  ignores the list, and a press that chooses another entry drops the question.

## Evidence

Host tests cover each window alone and all four on the real desktop.
`make desktop-session-smoke` carries a file into a folder with an emulated PS/2
mouse and opens both by double clicks.

## Limits

- One entry at a time is carried, and not between windows.
- The time between two presses can't be set.
- QEMU evidence only.
