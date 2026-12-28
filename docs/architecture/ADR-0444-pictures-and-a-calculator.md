# ADR-0444: Pictures and a calculator

## Context

WolfOS had programs that show what a program can do, but few that a person
would use: a picture could not be looked at, the desktop could not be saved as
one, and there was no calculator. WolfFiles opened every file as text.

## Decision

- `screenshot`, or the Print Screen key whatever has the focus, saves the
  desktop as `pictures/screenshot-N.bmp` in one transaction, without the
  pointer. A file holds 4 MiB: a desktop too large for 24 bits to a pixel is
  saved with 16, and two screens side by side with every second pixel.
- `view FILE.bmp` shows uncompressed BMP pictures of 8, 16, 24 and 32 bits.
  The kernel never reads a picture: the reader runs in Ring 3, and a file whose
  header and size don't agree is refused before a pixel is read. Left and Right
  show the other pictures in the folder.
- `calc` is a calculator, in a window or for one sum on the command line. It
  computes with decimals of nine places, so 0.1 + 0.2 is 0.3.
- Enter in WolfFiles shows a `.bmp` file with `view` and plays a `.wav` file
  with `play`. Only these built-in programs are started, never a program from
  the volume.
- Reading, writing and computing are pure modules of the model
  (`bmp`, `screenshot`, `calculator`), tested on the host.

## Evidence

Host tests write pictures of each format and read them back, cut a picture
short at every byte, and check the sums. `make desktop-session-smoke` saves the
desktop twice in QEMU, shows both files and compares the emulated screen with
them pixel by pixel, and uses the calculator.

## Limits

- No PNG or JPEG. A picture larger than 1024x768 is shown by leaving pixels out.
- The RAM disk of a start without a disk has room for one picture.
- QEMU evidence only.
