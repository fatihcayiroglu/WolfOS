# ADR-0622: Settings by what they are about

- Status: accepted
- Date: 2026-12-31

## Context

WolfSettings was one list of 56 rows, 20 of them shown at once, in the order
in which they had been added. What one looked for had to be scrolled to, rows
did not say what they do, and a setting without effect on the machine looked
like any other.

## Decision

- **Ten kinds.** Input devices, Display, Sound, Network, Personalisation,
  Accessibility, Storage, Security, Power and System stand at the left, with
  the settings of the chosen one at the right. A kind never has more rows than
  the window shows, which is asserted by a test. Down goes from the last row of
  a kind into the next, so that every setting is reached with two keys; Page
  goes from kind to kind.
- **Search.** Typed letters are looked for in names, descriptions and kinds, in
  the desktop's language and in English, with the Turkish letters as those they
  look like. Escape ends it. With nothing typed a space changes a setting, as
  before.
- **Each says what it does**, in at most two lines, in every language the
  desktop has; a test measures every row in each. Where the machine lacks what a
  setting needs, that is said there instead: no sound device, no brightness, no
  TPM, no second screen, no battery.
- **What nobody chooses is shown too**: the build, the processors, free memory,
  room for files, the battery, whether sleep is possible. These rows read what
  the kernel measured or say "None" or "Unknown"; no value is made up.
- **The sheet has a pane.** `sheet::Plan::pane` draws the columns at the left of
  a text window as places to go, for any of WolfOS's own applications. The text
  of the window stays complete, for the screen reader and the tests; the reader
  reads the chosen row and what it is for, without the pane.

## Consequences

`settings.conf` and the panel's quick settings are unchanged. The window needs
66 by 22 cells, which fit 640x480.
