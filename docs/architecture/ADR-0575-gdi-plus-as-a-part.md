# ADR-0575: GDI+, a part loaded when it is asked for

## Context

Programs with toolbars, pictures or documents of their own draw with GDI+ (`gdiplus.dll`):
SumatraPDF ends at once without it, WinMerge shows its pictures with it. It is a whole
library for 2D drawing of 600 functions: paths, brushes, pens, turned pictures, files of
pictures, text. `win` and `win32` are Ring 3 programs of at most 2 MiB, and `win32` has 47 KB
left. Most programs never ask for it.

## Decision

- **GDI+ is a library of Windows' own kind.** The crate `user/plus` becomes a PE file for each
  width, made by Rust's own linker. It draws by itself and asks only for what every program
  gets: the heap, files, device contexts and the letters of `gdi32`. So it is subject to the
  same rules as a program's own libraries: W^X, no call to WolfOS of its own.
- **It is in the kernel image, packed**, and so under its signature, as programs are
  (ADR-0562). `PART(number << 32 | offset, buffer, length)` (107) reads from it as `FONTS`
  does from the fonts; the desktop keeps nothing for it, and every program may read it.
- **WolfBridge loads it when somebody asks**: a program that is linked with it, one that
  loads it late, `LoadLibrary`. It always is WolfOS's own, whatever lies beside a program;
  `GetModuleHandle` finds it only once it is there, as on Windows.
- **What needs no Windows is tested on the host**: paths and what is inside them, regions,
  brushes, pens with their joins, caps and dashes, pixel formats, what image attributes
  do, scaling, setting text, and reading and writing files. PNG, JPEG and BMP are read by the code
  WolfDarwin has for them; GIF with its animations by a new one.
- **`GetGlyphOutline`** is new in `gdi32`: how large a letter is, its pixels in 5, 17 or 65 greys or
  one bit, and its outline with square or cubic curves.
- **Windows as SumatraPDF makes them**: one without a size is not on the desktop until it has one, and a client
  area that reaches into the title (tabs there) is seen whole, below the desktop's title.
- What else it asks for: `shlwapi`'s registry functions and `QISearch`, `urlmon`, and `uiautomationcore`,
  which says that nobody listens.

## Evidence

- `user/plus` has 25 host tests, `user/winpe` 74 with those of outlines, `user/cocoa` 36, and
  the model tests how the kernel answers `PART`.
- `tests/windows/plus` (`plus.exe`) is a program of ours for both widths that draws with GDI+ and looks at
  the pixels; the Windows smoke runs it in QEMU as 64-bit and as 32-bit.
- SumatraPDF 3.5.2 (64-bit, as its project published it) opens a PDF in QEMU: its tabs, tool bar,
  page and the change of pages by a key were looked at in pictures. It is not part of the smoke.
- The library is 448 000 and 409 088 bytes, and well under half of that in the kernel image.
- It was first built for x86-64-v2, and ended on QEMU's plain processor with an instruction of SSE4.1
  that this has not. It is built for every 64-bit processor now, as `win` is, and the smoke runs on that one.

## Limits

- No metafiles (EMF, WMF): a program is told they are not made. No GIF or TIFF is written, no file of
  several pictures, no pen of several lines beside each other, no fonts a program brings.
- Pictures with a palette become ones without when they are read.
- WolfOS has one family of letters, which every name of a family gives.
- Seen in QEMU only.
