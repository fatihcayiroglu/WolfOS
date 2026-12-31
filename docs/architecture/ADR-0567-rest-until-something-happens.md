# ADR-0567: Rest until something happens

## Context

WolfMonitor said that a program of another system that waits uses no processor time. That was
the clock's view, which sees who runs at each tick. The kernel's count of calls told
otherwise: an editor nobody touches made 1 200 calls a second, and the shell that waited for
it 600. WolfLinux, WolfDarwin and WolfBridge wait for many things at once (windows, keys,
sockets, children, other processes of their family), and WolfOS's calls each wait for one. So
they slept a tick, asked for everything, and slept again.

## Decision

- **One call waits for all of it.** `REST(ticks, known)` (106) comes back when there is input
  for a window or the terminal, a message on a port, a program of one's own that ended, or
  something from the network; or after so many ticks. `wolfos::rest` in Rust, `wolf_rest` in C.
- **Nothing is lost between looking and resting.** Every such place counts what happened, and
  all counts make one number. A program says the number it knew before it looked at everything,
  and does not rest if there is another by then. The number says nothing else: no program
  learns what happened to others, except that the network brought something while it has a
  connection of its own.
- **A family has such a number too**, in its shared memory: who changes something counts, then
  wakes those that sleep; who wants to sleep says so, then looks at the count.
- **What tells of nothing is looked at ten times a second**: a connection that ran out of time,
  an answer to a question. Timers and `inotify` say when they are due. A window that is still to
  be painted has the next tick, as before.
- **A check has the price.** `make desktop-cost-smoke` opens a program made with Qt, GTK, the
  Windows kit and AppKit each, and fails if one takes much more of the processor to open, more
  than 3% or too many calls a second while it waits, or much more memory than it did.

## Evidence

Host tests: each count is news for whom it concerns only, a number is never an error, the
family's threads lose no change. In QEMU on two processors:

| | ticks to open | calls a second at rest, before | now | memory |
|---|---|---|---|---|
| Qt's editor | 541 | 1 200 | 11 | 38 MiB |
| `l3afpad` (GTK 3) | 233 | not counted | 12 | 35 MiB |
| Notepad2 (Windows) | 27 | not counted | 89 | 10 MiB |
| libui's gallery (macOS) | 146 | not counted | 6 | 13 MiB |

## Limits

- What goes through the memory between a Windows program and one it started tells nobody, and
  is still looked at every tick while there is any.
- Programs of WolfOS's own that wait for a window use `WIN_EVENT`, which rests already.
- The ticks are those of QEMU's processor. No energy was measured, on no machine.
