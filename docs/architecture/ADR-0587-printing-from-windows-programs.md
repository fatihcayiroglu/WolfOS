# ADR-0587: Programs for Windows print, on the same printers and into PDF files

## Context

ADR-0586 made printers of the network known to WolfOS, and to programs for Linux through CUPS's place. A program for
Windows asks winspool for printers and draws its pages with GDI on a device context of the printer. WolfBridge said that
there was no printer.

## Decision

- **The printers** (`user/win/src/print.rs`) are those of `data/print/printers`, the first being the usual one, and
  behind them always `PDF file`, which asks where to save. A program that names a file in `DOCINFO` gets a PDF there.
- **A page is a picture**: `StartPage` gives the device context a white bitmap of the sheet at 300 dots an inch, or at
  150 or 200 if the program chooses that. So whatever GDI and GDI+ can draw can be printed, with one way of drawing.
  `GetDeviceCaps`, the map modes and device contexts like it go by the sheet.
- **`user/ipp/src/pages.rs`** turns the pictures into a PDF, piece by piece, so that one page is held at a time.
  Pages without colours are gray. The pictures are pressed by zlib's fixed codes (`squeeze.rs`): a page of text is
  some hundred KiB of 26 MiB.
- **How it is to be printed** (`user/winpe/src/paper.rs`): `DEVMODE` in its two widths, with nine sheets and sizes of a
  program's own, both ways up, copies, both sides and gray. The printer hears of it as IPP's attributes.
- **Questions**: `PrintDlg`, `PrintDlgEx` and `PageSetupDlg` show dialogs of our own, with pages from and to and what is
  marked as far as the program allows it. `DocumentProperties` answers and asks as well.
- **Permission**: the network is asked for as for sockets, when a document begins. A refusal is ERROR_ACCESS_DENIED.

## Evidence

- Host tests: modes read as they were written, sizes in pixels and points, a PDF whose table and pixels are read back.
- `make desktop-print-smoke`, in QEMU on one processor and on two, each for 64 and 32 bits: `prints.exe` finds the
  printers in both alphabets, writes two pages across into a file, with text and a circle at its place in tenths of a
  millimetre, lets go of a third, and prints on a small sheet in gray, three times. Notepad2, as it was published,
  prints from its own command, and its page arrives at the printer on the host.

## Limits

- **No printer of paper was tried**, and no Windows machine to compare with.
- Text in the PDF is a picture: it can be neither searched nor marked.
- The dialogs offer the usual sheets, not what the printer said it has. The printer decides about what it lacks.
- Raw bytes for a printer (`StartDocPrinter`, `WritePrinter`), XPS and the printing of .NET's libraries are not there.
- Hooks and templates of the program's own in the printing dialogs are not looked at.
