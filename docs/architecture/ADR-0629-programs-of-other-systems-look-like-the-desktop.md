# ADR-0629: Programs of other systems look like the desktop

- Status: accepted
- Date: 2026-12-31

## Context

A program could learn whether the desktop is dark, light or of high contrast
(ADR-0505), but not its accent, and only once it had a window. The colours of
the SDK were older than the desktop's own (ADR-0620). Programs for Linux,
Windows and macOS had the colours of the systems they were made for, whatever
the person had chosen.

## Decision

- **An `EV_LOOK` says the accent too**, in bits 7 to 9 of its code, and in bit
  10 that programs of other systems are to keep their own colours.
  `WIN_MOST(1, 0, 0)` says the same to who has no window yet. An accent an SDK
  does not know is amber.
- **The SDKs have the desktop's colours**, dark, light and strong, with each
  accent. A test compares what is read with what is under it.
- **No program is changed.** Each toolkit is told in the way it has for that:
  - *GTK 3 and 4* read `settings.ini` and `gtk.css`, *Qt 5 and 6* `kdeglobals`,
    which its KDE theme, a part of Qt itself, takes the colours from. WolfLinux
    answers for these files where the volume has none. A person's own go first.
    The names libadwaita asks for are there. A button that means something by
    its colour keeps it, and so does text with a style of its own.
  - *Windows' controls* stay light, as on Windows: programs write in black
    without asking. What is chosen has the accent. With high contrast all of
    `GetSysColor`'s colours are others, and `SPI_GETHIGHCONTRAST` says so. The
    registry has `AppsUseLightTheme` and `AccentColor` for programs that have a
    dark look of their own.
  - *AppKit's controls* are dark where macOS would have them so: in a program
    made for 10.14 or later that does not ask for the light look, in its
    `Info.plist` or by `setAppearance:`. `NSAppearance` says which it is. All
    others are light, with the accent.
- **A setting keeps programs as they are elsewhere**: "Other systems" in
  WolfSettings, or `programs=own` in `settings.conf`.

## Consequences

- Colours are read when a program starts. One that runs keeps those it has
  when the theme changes; WolfOS's own programs change at once.
- A program that draws all of itself, such as a game or a browser, looks as its
  makers wanted.
- Icons, letters and the shape of controls are still those of each toolkit.
