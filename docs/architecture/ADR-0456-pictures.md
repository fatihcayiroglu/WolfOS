# ADR-0456: PNG and JPEG, pictures of any size, and the screen's own pixels

## Context

`view` read BMP alone and showed a large picture by leaving pixels out. A
saved desktop had one pixel per unit of the canvas, whatever the scale, and
was reduced further to fit a file as BMP. It was always the whole desktop.

## Decision

- `deflate`, `png`, `jpeg` and `picture_view` are pure modules of the model,
  without memory of their own. `view` uses them in Ring 3; the kernel never
  reads a picture.
- PNG: every colour type and depth, transparency, interlaced or not. Each
  chunk's CRC is checked before a pixel is read, and the data's own checksum
  after the last.
- JPEG: baseline and progressive, 8 bits, grey, colour and four inks, with
  restarts. A picture in one scan is unpacked a band at a time; one in several
  needs memory for all of it.
- `view` keeps the file and reads it again for each size, making only the
  pixels the window shows: the mean of those a pixel stands for, or sharp
  squares when larger. So a picture of twelve million pixels takes the memory
  of its file and one strip of the window.
- `+` and `-` step through 5 to 800 %, `1` is the actual size, `0` fits; there
  are buttons for each. The arrows and the pointer move a picture that is
  larger than the window. The shape is always kept.
- The memory a desktop program maps grows to 32 MiB (16 MiB in one call), for
  a progressive picture of a full HD screen. The guard pages, W^X, the
  kernel's reserve and the count at a program's end are as before.
- A screenshot is PNG, painted anew at the screen's own pixels. Print Screen
  saves all screens, with Alt the window in use, with Shift the screen with
  the pointer; `screenshot [all|window|screen|1|2] [png|bmp]` does the same.
  Screens of different scales are saved together at the finer one's.
- A built-in program approved for consent may be 256 KiB, the most the kernel
  loads, not 32 KiB; it is still compared byte for byte.
- WolfFiles shows `.png`, `.jpg` and `.jpeg` files with `view`.

## Evidence

- Against libjpeg-turbo and libpng (through Pillow, on the development
  machine): 504 JPEG files (grey, 4:4:4, subsampled and CMYK; baseline and
  progressive; with and without restarts) and 60 PNG files. Every PNG, and
  every JPEG whose colours are not subsampled, has the same pixels.
- The model's tests hold six of those, make PNG files of every kind, cut files
  short at every byte, change bytes at random, and refuse endless scans and
  data that unpacks to more than the picture.
- `make desktop-session-smoke`: `view` shows a JPEG, a BMP, and a PNG of
  4096x2976 whole, in part and moved, compared with the emulated screen pixel
  by pixel. The pictures saved of a screen at 150 % and of a window are read
  back from the disk by the host and have the emulated screen's pixels.

## Limits

- A file holds 4 MiB, so many photographs from a camera don't fit, and a
  desktop so full that its PNG is larger is not saved.
- Colours stored at half the size are not blended when they are enlarged:
  edges between strong colours are a little rougher than libjpeg's.
- No arithmetic-coded, lossless, 12-bit or two-colour JPEG, no turning by a
  camera's note of how it was held, no colour profiles, no animation.
- 100 million pixels a picture, and 16,384 a side.
- QEMU evidence only.
