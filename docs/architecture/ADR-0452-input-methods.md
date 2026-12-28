# ADR-0452: Writing Chinese, Japanese and Korean

## Context

Chinese, Japanese and Korean have more characters than keys.

## Decision

- `model/src/input_method.rs` takes the keys before the window does while a
  layout with a method is chosen: Hangul letters join into syllables, Roman
  letters into kana and kana into words, and pinyin into Chinese words.
- `model/src/words.rs` finds the likeliest row of words for what was typed.
  The lists, 90,000 Chinese and 130,000 Japanese words with what kinds of word
  cost beside each other, are `boot/wolf-words.bin`, 4.2 MB, made by
  `scripts/build_word_resource.py`. The file stands behind the fonts in the
  same module and slot and is read in place.
- What is being written and nine choices a page show in a window at the
  cursor that never takes the focus. Digits, arrows, Space, Enter and the
  pointer choose. Words chosen come first until WolfOS stops; nothing about
  what was typed is written to disk.
- Finished text goes into WolfTerminal, WolfEditor, WolfFiles' name prompt or
  a program's window as if typed. When the focus moves, the text goes to the
  window it was written for. Lists and shortcuts get their keys unchanged.
- Without the file, Hangul and kana can still be written.

## Evidence

Host tests write words and sentences of each language, 18,000 random keys
keep the method whole, and a desk with the real word file is driven by keys
and pointer. In QEMU 你好, 日本語を話す and 한글 were written in WolfTerminal
from the CD; `qemu_desktop_writing_smoke.py` writes them, привет and مرحبا as
file names and in WolfEditor, and reads the disk. A damaged word file gives wrong words at worst, never a panic.

## Limits

- The first choice is not always the word meant: homophones such as 天気 and
  転記 may need another choice once.
- Simplified Chinese by pinyin only.
