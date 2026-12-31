# ADR-0627: What a person is used to

- Status: accepted
- Date: 2026-12-31

## Context

Which mouse button chooses, which way the wheel goes, how fast a second press
must come, how a clock counts, what opens a picture and which letter opens the
notices were the same for everybody. Copying something lost what was copied
before. WolfMonitor could end a program but not let it have more or less of the
processors. The clock's zone, updates, users and WolfStore were there, but only
for who knew the commands.

## Decision

- **`Habits`** (model) keeps them, each a line of `settings.conf` that is only
  there if it differs from what WolfOS does by itself. A line it cannot read
  changes nothing.
- **Seven keys of Left GUI can be exchanged** (notices, clipboard, taskbar,
  lock and the reader's three). A letter that another one has is exchanged
  with it, so no two are the same and none is lost.
- **Files are opened by kind**: pictures, sounds, texts and web pages, each by
  a program of WolfOS or by one in `/apps`. Such a program is started like any
  other there and asks for the file as it always must (ADR-0536); being chosen
  grants it nothing. "Open with another" does it once.
- **Wallpapers** are drawn like the first one, or are one colour. The kernel
  decodes no pictures.
- **What was copied before** (seven texts) is offered with Left GUI and V. It
  is only in memory; its menu empties it, and so does leaving the session.
- **Shares of the processors**: a program can have more or less, never more
  than what the kernel gives to programs at all.
- **Tasks type their command in WolfTerminal**: updating, going back, checking
  files, packages, users. One sees what is done and what comes of it, and there
  is one implementation. While something runs there, nothing is typed.

## Consequences

What this machine cannot do says so and why: there is no rollback without a
version before, and no update without WolfOS on the disk. WolfOS reads the
machine's clock and does not set it.
