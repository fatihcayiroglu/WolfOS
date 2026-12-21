# ADR-0330: Bounded WolfShell line editing and history

Status: implemented in the candidate branch; runtime acceptance pending CI.

## Context

ADR-0328 connects the normal boot desktop to WolfShell. Key encoding already
delivers CSI/SS3 cursor and editing keys, but the shell discarded these. An
append-only line made ordinary typos and recalling diagnostics difficult.
This follow-up deliberately avoids changes to the desktop manager, compositor,
window layout, filesystem, or driver configuration.

## Decision

Keep the command editor in the existing allocation-free shell, not in the
keyboard driver or the rendering layer.

- A 64-byte line holds complete UTF-8 code points and a byte-indexed editing
  cursor. WolfTerminal uses one cell per code point, including fallback
  characters; cursor movement and repaint measure cells, not encoded bytes.
  The normal desktop's 100-column terminal leaves room for the entire prompt
  and maximal line without wrapping. This is not a general grapheme editor.
- Left/Right, Home/End, Delete, Backspace, Ctrl-A/E/K/U and Ctrl-L operate on
  that line. Output uses the existing terminal escape parser, with no
  framebuffer access or new allocations.
- Sixteen immutable command snapshots form a bounded in-memory ring. Up/Down
  or Ctrl-P/N browse without executing; the first recall saves the exact
  draft and cursor. Returning to the draft restores both. Consecutive
  duplicates, empty, invalid, overlong, and shutdown commands are not added.
  History is not persisted or sent to the serial console.
- Tab extends only a unique, nonempty command prefix at the end of the line.
  It never executes a command. Ambiguous completions do nothing: `h`
  matches both `help` and `halt`, while `he` uniquely completes `help`.
- Split UTF-8 input is committed atomically; malformed sequences fail closed,
  never turning accidental or invalid bytes into a valid command. A line that
  exceeds capacity remains non-executable until Enter or Ctrl-C resets it.
  Unsupported or oversized escape sequences are drained within bounded state.
  Ctrl-C also abandons incomplete input sequences.

## Acceptance and limits

Host tests exercise cursor/erase output, UTF-8 capacity and corruption,
history wrap/dedup/draft restoration, unsupported escape sequences and
nonexecution of partial or invalid commands. The existing desktop P0 smoke
adds real QMP-driven PS/2 key sequences for editing, ambiguous and unique completion, recall and
draft restoration; the exact ordered serial command markers are required,
along with all prior mouse, screenshot, IRQ and guest shutdown checks.
The evidence validator has negative tests for missing, extra and reordered
command events.

No physical keyboard/display validation is claimed. No Ring 3 program
execution or persistent history is introduced. The existing power-policy
boundary is unchanged.
