# ADR-0349: Windows for Ring 3 programs

## Context

Desktop programs (ADR-0340 onwards) wrote only text to WolfTerminal. A
program needs a window of its own: a surface it draws into, its own
input, the frame, taskbar and window manager behaviour the desktop's own
applications have, and no way to reach another program's window.

## Decision

- Two program windows can exist at once. The desk keeps a record per
  window (`app_windows`): owner pid, size, title and a 32-event queue. A
  handle carries the slot and a generation, so a stale handle, or one of
  another process, is refused (EBADF).
- Calls 30 to 33 (`win_calls`): WIN_CREATE, WIN_DRAW (a WolfGFX list,
  ADR-0348), WIN_EVENT and WIN_DESTROY. They are requests the desktop
  answers between slices (ADR-0343); titles and lists are copied in
  through the program's own page tables first. WIN_EVENT with a timeout
  leaves the program waiting with no slice used until an event comes or
  up to 1000 ticks pass; the record is checked writable before an event
  is taken, so none is lost to a bad address.
- A program window is an ordinary desk application: frame, title from
  the program, taskbar button while open, Alt-Tab, minimise, maximise and
  grip resize (64x48 to 480x320, within the work area). A resize clears
  the surface and queues RESIZE; the close button queues CLOSE and the
  program decides.
- Keys go to the focused window through its own keymap on the desktop's
  layout, as HID usage, up or down, and the text typed. Pointer moves and
  buttons arrive in window coordinates; moves fold into a move still
  waiting, so they never crowd out keys and presses. Focus changes are
  events too. Each record says how many events were dropped and how many
  still wait.
- When a process ends, by itself, by a fault or by `kill`, the desktop
  closes every window it still had before its exit is reported
  (`WOLFOS_APP_WINDOWS_CLOSED`).
- `paint` (user/apps/paint.S) is the first such program. The desktop
  session smoke installs it on WolfFS, runs it from there, draws with B
  (a screendump shows the box) and closes it with Q, then runs it again
  in the background and kills it, and checks its window is reclaimed.

## Consequences

Programs get windows without any access to the compositor, the
framebuffer or each other. Two slots and 480x320 keep the boot-time
buffers fixed (.bss); more and larger windows need user memory beyond
one data page and a heap first. This is emulator evidence only.
