# ADR-0460: A desktop that can be heard, enlarged and used without a mouse

## Context

ADR-0458 brought contrast, sticky keys and a larger pointer. Someone who does
not see the screen, or only a part of it, or holds no mouse, still could not use
WolfOS. Applications opened only with the mouse or the launcher, some scripts
had no font, and WolfFiles broke words where a row ended.

## Decision

- **A voice of WolfOS's own**, in the kernel's model crate, without floats and
  without a network. `speech_english.rs` and `speech_turkish.rs` turn words
  into sounds, `speech_voice.rs` turns sounds into 48 kHz PCM. Another language
  is a table of rules and its numbers. English spelling comes from trees learnt
  from the CMU Pronouncing Dictionary (BSD licence, beside the data), made by
  `scripts/build_english_speech.py`; Turkish is written as it is said.
- **It is heard through WolfAudio**, as a stream of the desktop's in the same
  mixer as programs. Without an admitted sound device the reader writes only,
  and `access` and WolfSettings say so. Normal boot admits none.
- **A screen reader** says the window, its kind and what is chosen; letters as
  they are typed and taken back; what a command answers. A line at the bottom
  shows the same, breaking between words, a screenful at a time. Left Ctrl
  hushes it, Left GUI+P holds it and lets it go on where it was.
- **Secrets are not said.** What follows a word such as *password* or *parola*
  is "hidden", and the log has times and lengths, never words.
- **A tree of what can be used.** A program tells what its window is made of
  with one call, `WIN_ACCESS` (81). The desktop checks the whole list, copies
  it, and refuses one that gives a password a value. It is bound to the
  caller's window, and no program can read another's. The Rust and C SDKs make
  the list and move the keyboard through it. `access tree` shows all of it.
- **A magnifier** from 150 to 800 percent: the screen, a lens at the pointer, or
  a strip along an edge. It follows the pointer or the keyboard, whichever was
  used last. What it shows is drawn anew at that size, not blown up. The
  pointer's place on the desktop does not change with it, so clicks land where
  they look to.
- **No mouse needed.** Left GUI with a number opens an application, with T goes
  to the taskbar, with arrows places a window, with Alt moves it and with Shift
  too resizes it. Tab and Shift+Tab go along lists. The number pad can be the
  mouse. Escape leaves a menu, a question or the taskbar; Alt+F4 closes a
  window.
- **Commands** open WolfSettings, WolfFiles, WolfMonitor and WolfEditor:
  `settings`, `files`, `monitor`, `editor` and `open`, completed by Tab.
- **WolfFiles** has columns for name, kind and size that fit its window, which
  can change its size. A long name keeps its beginning and its end, a path its
  end, and never half a letter. Long files scroll.
- **An installed disk has room for it.** Fonts, words and voice are over the
  14 MiB a slot had for them. They go on in the last 6 MiB of their kernel's
  16, so disks from before take the update, and their previous kernel stays.
- **Scripts.** Sinhala, Khmer, Myanmar, Tibetan, Syriac and Mongolian have fonts
  and their shaping; emoji and more symbols are there.
- Every choice is in WolfSettings and kept in `settings.conf`.

## Evidence

On QEMU:

- `make wolfaudio-desktop-smoke` records what the sound device plays and
  compares it with the voice's own samples, frame by frame: English and Turkish,
  held and resumed at the next frame, and hushed. It measures the time from the
  key to the first sound and the processor's share.
- `make desktop-session-smoke` compares the magnified screen, the lens and the
  strip with a screen that is as fine, pixel by pixel. It clicks the
  calculator's keys at every scale from 75 to 400 percent, at every
  magnification in all three shapes and with the number pad, uses it by the
  keyboard alone, and finds the settings again after a restart. Beside a
  screen at 150 percent, a second one is magnified in each of its four turns.

Host tests go through every width of WolfFiles, random lists of parts, and the
shaping of words that HarfBuzz shaped.

Measured in QEMU without hardware acceleration, so many times slower than a
machine:

- Voice: first sound 135 ms after the key, 1.3 to 1.5 percent of a processor
  while it speaks.
- Magnifier: the share of a processor the desktop took for 20 pointer moves a
  second, at 300 percent.

  | Screen | Off | Whole screen, at rest | Lens | Strip |
  | --- | --- | --- | --- | --- |
  | 1280x720 | 4 % | 3 % | 13 % | 5 % |
  | 1920x1080 | 5 % | 3 % | 18 % | 7 % |
  | 3840x2160 | 9 % | 3 % | 52 % | 13 % |
  | 7680x4320 | 25 % | 3 % | 100 % | 32 % |

  "At rest" is while the pointer stays inside the part shown. Drawing the
  whole screen anew took 10, 20, 70 and 250 ms. At 8K the lens kept the
  emulated processor busy: there it may lag behind the pointer.
- Memory: 0.8 MiB more for the kernel with its buffers, 2.0 MiB more for fonts
  and words. The ISO grew by 2.5 MiB to 22.3 MiB.

## Limits

- The voice is a simple one. English words were checked with a recognizer, which
  heard most of them; no person who needs a screen reader has tried it, and
  Turkish was checked against its rules only.
- Other languages are spelt with the rules of the language chosen.
- A program that sends no list is read by the text it draws.
- A physical sound device, screen or keyboard was not tried.
- The scale and the magnification together end at 800 percent.
- The reader's line can lie outside the magnified part of the screen.
- Syriac's abbreviation mark (U+070F) has no line over the letters.
- With the number pad as the mouse it types no digits.
