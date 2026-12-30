# ADR-0563: Windows as large as the screen, and what GTK programs ask for

## Context

A program's window had at most 1024x768 pixels (ADR-0443), whatever screen there was: a
maximised program left most of a larger one empty. Published GTK 3 programs, the first
large Linux programs with windows, drew a title bar inside WolfOS's own, said that there
is no `/proc/mounts`, and could not learn when a file changed.

## Decision

- **A window may be as large as 1920x1080, if there is memory for it.** 1024x768 is sure
  for each of the four windows, as before. More comes from memory that is free when a
  window is made or its size changed; if there is none, it is as large as is sure.
- **A window that gets another size keeps what it shows** until its program has drawn it
  again; only what is new is empty. It was cleared before, and one that changes its size
  as its texts come, as GTK's do, was dark each time for up to a second.
- Programs ask how large a window can be now: call 104, `Window::most()` in Rust,
  `wolf_win_most` in C. WolfWin and WolfDarwin tell their programs a screen of that size,
  and WolfLinux's Wayland server a display of that size.
- **The desktop has the frames.** The Wayland server says so in `xdg-decoration`, as
  before, and also as KDE's older `org_kde_kwin_server_decoration_manager`, the one that
  GTK 3 knows. A program then draws no title bar of its own, unless it wants to: one with
  buttons in its title bar keeps it, inside the desktop's frame.
- **`/proc` says what is known**: mounts, processor, memory, uptime, version, and of the
  program itself its words, name, state, memory and regions. A file there is written when
  it is opened. What is not known is 0, or the file is not there. A program is told of its
  own process only, and of the memory it may have, as `sysinfo` does.
  `/etc/passwd` and `/etc/group` name the one person there is, if the volume has none.
- **Programs learn how much room there is**: call 105 says how large the volume is they
  write on and what is free, in KiB. `statfs`, `GetDiskFreeSpaceEx`, macOS' `statfs`,
  `statvfs` and `NSFileManager` answer with it.
- **`inotify` compares.** WolfOS tells nobody of changes, so while a program watches, what
  is there is looked at twice a second, and what is different is told: also what another
  program did. In a folder of more than 64 files some are looked at closely each time.

## Evidence

- Host tests: sizes with and without memory for them; what stays of a window's picture
  when it grows, shrinks or gets finer; the server's answer to who asks for
  frames; each file of `/proc`, one of them against Linux' own; what `inotify` tells for
  each kind of change, and that events nobody reads don't pile up.
- `tests/linux/net.c` asks for both, and for the room, on Linux itself and in WolfOS; the
  checks for Windows and macOS ask for the room too.
- `make desktop-gtk-smoke`: in QEMU, on one processor and on two, two GTK 3 programs run
  as Ubuntu published them. In an editor, `l3afpad`, a text is typed and saved by GTK's
  own dialog; `gtk3-widget-factory` shows all of GTK's controls, and some are used.

## Limits

- Four program windows at a time, none larger than 1920x1080.
- `inotify` misses what is made and removed again within half a second, and a change that
  keeps both size and second. Moves are told as a removal and a new file. Who reads a
  file or opens it is not told, nor changes of who may use it.
- Names on WolfFS have at most 32 bytes and paths eight parts, less than many Linux
  programs' own files: those need shorter names. (ADR-0564: 255 bytes and 32 parts.)
- `/proc` has no other processes, and no `task` or `fd` folder to list.
- QEMU evidence only; no screen of a real machine was tried.
