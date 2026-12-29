# ADR-0533: The desktop's language

## Context

The screen reader and the lock screen have Turkish words; everything else on the
desktop, and every program that came with WolfOS, wrote English only. A program
had no way to know what the person reads.

## Decision

- `Setup.words` is the language that is written, apart from the one that is spoken. It is
  chosen in WolfSettings ("Language") or with `language en|tr`; the command changes the voice too. In
  `settings.conf` it is `language=`, written only where it is not the voice's, so that a
  file with `voice=tr` from before means both.
- English is written in the code where it is used and is the key to the others in
  `model/src/desk_words.rs`. What has no translation stays English. Spaces and
  escape sequences around a word stay, and a column begins where it did.
- Only the desktop's own words are looked up. Names of files, windows, networks
  and what programs write are never passed through it: a folder called `folder` keeps its name.
- WolfFiles, WolfEditor, WolfSettings, WolfMonitor's first page, the status bar, notices of the
  desktop's own, the panel, the launcher (which finds both names) and the lock screen
  follow at once, without a restart.
- Programs hear it in the event about the desktop's look (`EV_LOOK`, four bits of its
  code, 0 for English): `Look::language` and `Look::own` in the Rust SDK, `wolf_look.language`
  in C. A language a program doesn't know is English. The calculator, the pictures and the
  sounds have Turkish words and window titles.

## Evidence

- Host tests: no word is there twice; every row of WolfSettings and every note of
  WolfFiles has Turkish words that fit their columns and widths from 28 cells on; the
  windows change together and back; programs are told; the old file means both.
- `qemu_desktop_comfort_smoke.py`: WolfSettings, the calculator and its title change
  while they are open, are as before in English to the pixel, and the choice is there after a restart.

## Limits

- Two languages. No plural forms or word order beyond what a phrase holds.
- What WolfShell's commands answer, `help`, the remaining pages of WolfMonitor in part, and the
  other programs are English. Windows programs are told English (United States).
