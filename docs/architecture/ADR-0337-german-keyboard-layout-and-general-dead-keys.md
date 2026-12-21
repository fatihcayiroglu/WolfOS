# ADR-0337: German keyboard layout and general dead keys

## Context

The desktop offered two keyboard layouts, US and Turkish Q, and one dead
key (Turkish Q's Shift+3 circumflex) handled as a special case. Extending
Unicode input to more languages needs more layouts and more accents
without one special case each. The font already draws Latin-1 accented
letters, but not every sign a European keyboard types.

## Decision

- `hid_keymap` gains `Layout::German`, German QWERTZ as DIN 2137 T1
  describes it: Y and Z swapped, ä ö ü ß, `#'`, `+*~`, `<>|`, and AltGr's
  `@ € µ ² ³ { [ ] } \ ~ |`. Right Alt is AltGr on German as on
  Turkish Q. Ctrl keeps the US letters, so Ctrl+Z is still Ctrl+Z.
- Dead keys become one mechanism: a layout says which key, with which
  Shift state, starts which `Accent` (circumflex, acute or grave); the
  next letter composes when Latin-1 or Latin-5 has the letter, Space types
  the accent's own sign, a second dead key types both signs, Backspace or
  Escape drops it, and anything else types the sign and then itself.
  Turkish Q's behaviour is unchanged. German's `^` (left of 1) is a dead
  circumflex (Shift gives `°`), the key left of Backspace a dead acute and,
  with Shift, a dead grave.
- The desktop's layouts are Turkish Q, US and German, in that order:
  WolfSettings' Right and Left step through them, `layout de` in the
  terminal selects German, the status bar shows `de`, and `settings.conf`
  keeps `layout=de` (ADR-0336). The shell's help lists the three.
- The terminal font gains `§ ´ ² ³` and draws `µ` as `μ`, so everything
  the German layout types has its own glyph; a test checks the whole set.

## Consequences

- Other layouts (French AZERTY, Turkish F, …) can be added as a table and
  their dead keys as rows in `dead_key_at`.
- Characters wider than one cell and combining marks are still drawn one
  cell per scalar; that is separate work.
- Evidence is host tests only; QEMU types with US positions and the
  desktop smoke does not switch to German. Nothing here is validated on
  physical hardware.
