# ADR-0572: Installed Linux programs in the desktop's menu, and longer command lines

## Context

A package that WolfLinux installed (ADR-0571) could only be started by who knew what its program
is called and typed it. A line in WolfTerminal was at most 64 bytes, a path on it 128, and a
program got at most seven words of 128 bytes in all: too few for most programs from elsewhere.

## Decision

- After installing and removing, WolfLinux reads the `.desktop` files in `/usr/share/applications`
  and writes one small file for each program: its name is what the menu shows, and in it are the
  words of `Exec`, a line each. These files are in `data/linux/var/lib/wolfos/menu`.
- The desktop lists the names in that one folder when the menu opens, and starts
  `linux --menu NAME`. It reads none of the files: their format, quotes and `%` codes are only
  known in Ring 3. A name has at most 32 bytes, as all in the menu.
- Any Linux program may write to that folder, as to all of WolfLinux' files. So a name there is
  not to be trusted more than one in a window's title; what it starts has the rights of WolfLinux
  and never another program's.
- A line in WolfTerminal has up to 256 bytes, a path the shell makes 256, and a program is given up
  to 63 words of 1024 bytes in all. They take at most half of the page a program begins on.

## Evidence

Host tests: `.desktop` files as the specification writes them and wrong ones, the menu's files after
installing and removing, the launcher with such a name, and words at their limits.
`make desktop-apps-smoke` finds an installed package's program in the menu and starts it.

## Limits

- Names are the English ones; `Name[tr]` is not looked at. There are no icons of their own.
- An AppImage is not put in the menu.
- At most 40 programs; of two with one name, the first.
- QEMU evidence only.
