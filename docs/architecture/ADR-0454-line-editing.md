# ADR-0454: One line editor and one clipboard

## Context

The shell's line had a cursor but no selection, WolfFiles' prompt neither, and
Left and Right went against the arrow in Hebrew and Arabic text.

## Decision

- `model/src/line_edit.rs` holds a line, its cursor and its selection. The
  shell and WolfFiles' prompt use it; WolfEditor uses its movement.
- Left and Right go to the cluster seen there. They ask the function that
  orders the row for drawing (`bidi::arrange`), so the two can't differ.
  Backspace and Delete go by the order of the text.
- With Shift the arrows, Home and End select; with Ctrl they go by words.
  Ctrl+C, Ctrl+X and Ctrl+V are the same in all three, on one clipboard, and
  Ctrl+A selects all in WolfEditor and the prompt. In the shell Ctrl+A is
  still the line's beginning, and Ctrl+C without a selection still cancels.
- A paste into a line is the clipboard's first line without controls, so it
  never runs a command.
- `ls` says `folder` in a column of its own, as WolfFiles does. A row with
  columns stays at the left whatever its script (ADR-0447).

## Evidence

3,000 rows of mixed scripts: the arrows reach every place once. Host tests
copy between the shell, WolfFiles and WolfEditor. In QEMU a Hebrew folder was
made, listed, selected, copied and pasted.

## Limits

- In a row of more than 256 clusters the arrows go by the text's order.
- In a row that wraps the arrows take it as one row.
- Programs draw their own text; their clipboard is ADR-0553, which also made it
  larger than the 1024 bytes it had here.
