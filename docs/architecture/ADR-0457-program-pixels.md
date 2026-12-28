# ADR-0457: Programs' windows at the screen's own pixels

## Context

The desktop's own windows are drawn at the screen's resolution (ADR-0445), but
a program's window was one pixel to a unit and enlarged: at 200 % everything in
it was made of squares, at 150 % it was blurred. Its text knew only WolfOS's
own designs, so Arabic or Chinese showed as missing.

## Decision

- A program's window keeps `percent` pixels to a hundred units: as many as the
  finest screen shows. Its lists stay in units. WolfGFX puts every shape at
  its pixels; at 100 % the pixels are as before.
- TEXT is set by the desktop's own painter and typesetter: smooth at every
  size, with the fonts, joining, marks and direction of every script the
  desktop has (`text_line`, shared with the titles and bars).
- STRETCH draws part of an image over a size in units. An image with as many
  pixels as the window has there is copied pixel by pixel; others are
  averaged by area and alpha.
- The SCALE event tells a program the percent. What it had drawn stays, in
  larger or coarser squares, so one that doesn't know the event loses nothing.
- `view` counts in the screen's pixels: 1:1 is one pixel of the picture to one
  of the screen at any scale.
- The windows' memory is taken from RAM when the desktop starts, a 64th of
  what is free for each of four, from 3 to 48 MiB, not from the kernel's
  image, and given back when the desktop ends. A window too large for that at a scale gets 300, 200 or 100 %.
- Work stays bounded: a list writes at most what a full list writes at 100 %
  (201 million pixels), and triangles have their budget times up to four.
  What goes past is left out and counted.

## Evidence

- Host tests: each shape at 2, 3 and 4 times the size is the same picture with
  larger squares; halves meet without a gap or an overlap, and lines and
  images are whole, at each of the nine scales from 75 to 400 %; the budgets;
  a window told of a new scale; one without room for it.
- `make desktop-session-smoke`: a picture shown by `view` at 150 % has the
  screen's own pixels.

## Cost

In QEMU without hardware acceleration, on a shared machine:

- Drawing everything after a change of size, as `WOLFOS_DESKTOP_DRAWN` says to
  the nearest 10 ms: 10 to 20 ms at 1280x720 and 1920x1080, 20 to 30 at
  2560x1440, 60 to 100 at 3840x2160, 160 to 230 at 7680x4320. Usually only
  what changed is drawn.
- The desktop is ready 2.4 s after QEMU starts, 0.2 s after the kernel's
  first line, with the fonts and the words read from the medium.
- The kernel's file is 2.3 MB. Fonts, notices and words are 14.3 MB beside it.

## Limits

- On two screens of different scales the coarser one shows the finer one's
  pixels averaged.
- The programs' own layouts count letters as one cell: a program that places
  text beside Chinese must count two.
- QEMU evidence only.
