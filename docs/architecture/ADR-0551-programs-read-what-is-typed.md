# ADR-0551: Programs read what is typed in WolfTerminal

Status: accepted.

## Context

A program in WolfTerminal could only write lines. No shell, no question with an
answer, nothing that reacts to a key could run, be it one of WolfOS's own or one
for Linux, macOS or Windows (ADR-0515, ADR-0541, ADR-0544).

## Decision

- **Keys go to the program WolfTerminal waits for**, and to those it started. Any
  other program has no terminal: it reads nothing, and what it writes can neither
  move the cursor nor choose colours. Nothing that was typed goes from one program
  to the next, or to the shell.
- **At first a whole line is read at a time.** The person sees it and can change
  it: Backspace takes a letter with all its marks, Ctrl-W a word, Ctrl-U all of
  it. Ctrl-D ends the input. A program can ask for each key instead, unseen. It
  then also gets the keys, up to 256, that were typed for lines and not read yet,
  as they were pressed.
- **Ctrl-C ends the program**, unless it said that it wants to hear of it. If it
  then does not ask within two seconds, the next Ctrl-C ends it all the same. A
  program may also ask for Ctrl-C as a key.
- Three system calls: `TERM_READ` (98), `TERM_MODE` (99), which also tells the
  size and how often Ctrl-C was pressed, and `TERM_WRITE` (100), which shows up to
  1024 bytes at once and says where the cursor then is. They are in both SDKs.
  When a program ends, its colours, its region and a hidden cursor go with it.
- **WolfLinux** has a terminal as Linux has it: `termios`, the window's size,
  groups in the foreground, `SIGINT` and `SIGWINCH`, `poll` and `epoll`. A family of
  processes shares one. `TERM` is `linux`. The same program tests it on Linux.
- **WolfDarwin** has the same with macOS' numbers.
- **WolfBridge** has a console: lines, letters or keys (`ReadConsoleInput`), modes,
  the cursor, colours, sequences where a program asks for them, `_getch`, Ctrl-C by
  handlers and by C's `signal`.
- `calc -` answers each line that is typed, and ends as for the last.

## Evidence

- `make desktop-comfort-smoke`: lines for `calc -`, until Ctrl-D.
- Host tests of the model: lines, wide letters and marks, the end, modes, a Ctrl-C
  that is not heard, who may read. Of the desktop: a program in the foreground, the
  shell that hears none of it, the size, colours that do not stay.
- `make linux-programs` runs `tests/linux/typed.c` in a terminal of the runner's
  Linux; `make desktop-linux-smoke` types the same at WolfOS: 46 of 46 checks. There
  one also types at `dash`: a sum, a file written until Ctrl-D, a program that
  Ctrl-C ends while the shell goes on.
- `make desktop-mac-smoke`: the same program, built for macOS.
- `make desktop-windows-smoke`: `typed.exe`, for 64 and 32 bits.

## Limits

- No stopping with Ctrl-Z, and so no `fg` and `bg`; who reads without being in the
  foreground is told of an error.
- One terminal, and it has no other screen to go to and come back from. Linux'
  terminal has none either, so programs know what to do.
- A program for Windows gives colours only to what it writes or has just filled,
  can not read what is on the screen, and tells no other program of Ctrl-C.
- What programs for Windows get of keys other than letters and digits is without
  the key's own number, which differs between keyboards.
- No mouse in programs. QEMU evidence; there was no Windows or macOS to compare with.
