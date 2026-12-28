# ADR-0451: Keyboard layouts for many languages

## Context

Three layouts could be chosen: Turkish Q, US and German. Text in other
scripts could be shown but not typed.

## Decision

- 51 more layouts come from xkeyboard-config as tables of keys
  (`model/src/key_sheets.rs`, made by `scripts/build_key_layouts.py`), with
  AltGr levels, dead keys and Caps Lock for letters alone. The kernel's one
  keymap uses them; the three it had stay as they are.
- With Ctrl held a key keeps its US letter in every layout, as decided in
  ADR-0337, so shortcuts work under Greek or Arabic too.
- `layouts` lists the codes and `layout CODE` chooses one; WolfSettings steps
  through all. Left GUI+Space changes between the last two, and both are kept
  in `settings.conf`.

## Evidence

Host tests type words in Greek, Russian, French and Arabic through
the keymap, and check that every layout is found by its code. Files written
before still load.

## Limits

- Characters above U+FFFF and unassigned ones that a few layouts have are
  left out; the generator names them.
- The layouts were compared with their source, not with real keyboards.
