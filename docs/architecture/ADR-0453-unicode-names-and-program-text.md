# ADR-0453: File names and program output in every script

## Context

WolfFS took any UTF-8 name but the shell, WolfFiles and the VFS only printable
ASCII, and a program's output was cut to ASCII.

## Decision

- One rule for every layer, `unicode_text::may_name`: a name is assigned
  characters in Normalization Form C, without controls, direction marks or
  other characters that act unseen, without `/`, and does not begin with a
  mark. WolfFS refuses to write anything else and refuses to mount it.
- What a person types is brought to Form C first, so `ü` typed in one or two
  characters names one file. A program gives names as WolfFS keeps them; one
  in another form is refused, not quietly changed.
- Search ignores case in every script, and finds `ı` and `İ` as `i`.
- `PUTC` takes UTF-8 bytes; what acts is still shown as a missing character
  by the shell, so output can't move the cursor or change the prompt.
- WolfFiles streams its text into its window. A fixed buffer of 2048 bytes
  held a window of Latin text, not one of Devanagari.

## Evidence

All 19,074 cases of Unicode's NormalizationTest.txt pass. Host tests create,
rename, find and copy names in Turkish, Japanese, Hebrew, Arabic and Hindi.

## Limits

- A name has 32 bytes, so about ten Chinese or Japanese characters.
- A kernel older than this one does not mount a volume that holds such
  names. It changes nothing on it. This matters after going back to an older
  system.
- Names that look alike in two scripts are not told apart.
