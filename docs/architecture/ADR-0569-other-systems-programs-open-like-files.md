# ADR-0569: Programs for other systems open as any file does

## Context

WolfFiles started a program for Linux or macOS by its first bytes (ADR-0544) and one for
Windows by its name. Three things still asked the person to know which layer runs what:
WolfTerminal wanted `run linux FILE`; an application for macOS is a folder, which only opened
as a folder; and a package had to be installed by typing `pkg install FILE`. An application
that was started by hand from its folder did not find what is in it, and what the person
chose in it was gone when it ended.

## Decision

- One place says what opens a file: `wolfos_model::file_kinds`. WolfFiles, `open FILE` and now
  `run FILE [words]` ask it. No name of a layer has to be typed; `run linux FILE` stays.
- `run NAME` means a program of WolfOS first. A file of that name does not hide it.
- A folder called `….app` with `Contents/MacOS` in it is opened as one program. Shift and Enter,
  or Shift and two clicks, look inside. The kernel only says that it is for `mac`; reading
  `Info.plist` is done in Ring 3 by `mac`, which takes a name from it only if it is one name.
- `Info.plist` and other property lists are read as XML and in the binary form. Lengths, depth
  and the count of values are bounded: the file is the application's, and not trusted.
- `NSBundle` knows its folder, its `Info.plist`, its files (also those of a language) and its
  `.strings`. `NSUserDefaults` is kept in `~/Library/Preferences` of the program's own files,
  written new and then put in place. `NSPropertyListSerialization` writes XML.
- A `.wpkg` is opened by WolfStore. It gives the package to the desktop, which asks the person as
  it always did (ADR-0536). Nothing is installed by the clicks alone, and one whose signature is
  not of a publisher the person trusts is refused as before.

No program gets more rights by being opened this way: each runs in the same layer, with the
same files and the same questions as when it is named.

## Evidence

Host tests: what opens which name and folder, both keys in WolfFiles, `run` and `open` in the
shell, property lists in both forms (one made by Python's `plistlib`), damaged ones, `.strings`.

`make desktop-open-smoke`: two clicks each on a program for Linux, for Windows and for macOS, on
an application's folder and on a package. The application checks its own folder and finds in its
second run what it kept in the first; the package is there only after the person said yes.

## Limits

- A program for ARM processors is not started, also not from an application for both.
- Frameworks inside an application are loaded since ADR-0580.
- WolfDarwin says to programs that the person's language is English.
- WolfPkg packages still hold one program for WolfOS each. AppImage, DEB, RPM and Flatpak are
  not opened yet.
- QEMU evidence only.
