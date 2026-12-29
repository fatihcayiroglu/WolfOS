# ADR-0497: Desktops of one's own

## Context

There were always four desktops, called by their numbers (ADR-0490), and both
screens changed together.

## Decision

- There are one to eight desktops, four at first. The task view (ADR-0495) has
  a box for each and one that adds another. A window carried to that one gets a
  new desktop.
- In the task view: Insert adds a desktop, F2 or the secondary button names
  one, Ctrl+Left and Ctrl+Right move the one shown, Ctrl+Delete or the cross on
  its box removes it. A box can be carried to another place. What is carried is
  shown by a frame around the box it would go to.
- The windows of a removed desktop go to the one before it. The last desktop
  can't be removed, so no window can be lost.
- A name has 24 bytes in any script, written with the layout and the input
  method in use. The screen reader hears it and what was done.
- WolfSettings has a row *Desktops*: all screens change together, or each has
  its own. Then Left GUI and Ctrl with an arrow or a number changes the screen
  one is at, and the task view opens there. A window carried to another screen
  is on the desktop shown there. Without a second screen they are together, and
  no window stays out of reach.
- `wolfos_model::spaces` holds all of it. The names and the order are kept in
  `desktops.conf`, written only when something was changed.

## Evidence

Host tests do 50,000 random steps after which every window and screen has a
desktop, and use the real desktop state by keys and by mouse, on one and on two
screens, and after the file is read again.

## Limits

- Names that differ only in case, or not at all, are allowed.
- A window is on one desktop, not on all.
- QEMU evidence only.
