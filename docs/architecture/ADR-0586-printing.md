# ADR-0586: Files and programs print on printers of the network, without drivers

## Context

Nothing could be printed. Programs for Linux wrote PDF files at most (ADR-0578), and their printing dialogs showed no
printer. Printers sold for about ten years speak the Internet Printing Protocol (RFC 8010, RFC 8011) and take PDF or
JPEG as it is, so that no driver is needed for them.

## Decision

- **The protocol** is a crate of its own (`user/ipp`), without a system below it: messages, HTTP with lengths and
  pieces, sheets and their names, PPD files, and the talk with a printer, which never waits. All of it is bounded,
  and what a printer sends is not trusted.
- **`print`** is a program in Ring 3 as others are (`user/print`): `run print add NAME ipp://ADDRESS/ipp/print`,
  `run print`, `run print FILE [on NAME] [copies N] [sheet A4] [both] [gray]`, `default` and `remove`. It asks the
  printer what it can do, sends the file in pieces, and follows the job to its end. The list is the text file
  `data/print/printers`; its first line is the usual printer.
- **Programs for Linux** (`user/linux/src/print.rs`) speak to CUPS by `/run/cups/cups.sock` or port 631 of this
  machine. Who calls there reaches a server in the program's own process, which knows the printers of the list. It
  answers what printing dialogs ask, with a PPD file made from what the printer said, and hands jobs on under the
  names IPP has for the choices. Nothing is stored on the way. Without a printer in the list nobody answers there,
  as where CUPS is not installed.
- **Permission**: the program that prints needs the person's leave for the network, `print` as any other. WolfLinux
  asks for it when the program calls CUPS, before a printer hears of it.

## Evidence

- Host tests of `user/ipp`: messages read as they were written, broken and cut ones, 300 KB through lines that take a
  few bytes at a time, printers that do not answer, sheets, PPD files.
- `make desktop-print-smoke`, on one processor and on two, in QEMU, with a printer of our own in Python
  (`scripts/ipp_printer.py`), written apart and strict: a PDF arrives byte for byte with all wishes; a printer that
  is not there, one that gives up, and a file of no kind it knows each end with their own status. Then l3afpad, as
  Ubuntu published it, prints from GTK 3's dialog by Ubuntu's own CUPS library. The dialog lists the printer and
  chooses it, two copies are wished, and the PDF that arrives has the letters that were typed.

## Limits

- **No printer of paper was tried.** The evidence is a program on the host.
- Printers are named by the person: they are not found by themselves (mDNS).
- Only `ipp://`, so what is printed crosses the network in the clear. `ipps://` and passwords are refused.
- A printer has to know the file's format itself. Nothing is turned into its pixels, so old printers do not work.
- Programs for Windows and macOS do not print yet, and the native applications have no command for it.
