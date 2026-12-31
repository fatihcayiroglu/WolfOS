# ADR-0573: WolfBridge runs the first real applications

## Context

WolfBridge was built with programs of our own and a few small published ones (ADR-0515 … ADR-0552).
"Extend compatibility" has no end; a list of applications has one. So published programs were taken
as their projects publish them, unchanged, and whatever stopped them was made: ripgrep, jq, SQLite,
CPython, Go's gofmt, 7-Zip with its windows, PuTTY, Notepad++ and Chocolate Doom.

## Decision

- What an application asks for is made as Windows documents it, for every program. Nothing looks at
  a program's name.
- What WolfOS does not have is refused with the error Windows has for it: printers, MIDI, themes,
  certificates, a network card's address, changes of the system's time, rights over other accounts.
  A program then does what it does on a Windows without them.
- A function that is missing gets a stub that ends the program with the function's name when it is
  called, as before; a missing library is said when the program starts.
- Groups that came with these applications, in `user/win/src`:
  - `fiber`, `lock`, `pool`: fibers, slim locks and condition variables, waiting on an address, and
    work given to a pool of threads. Calls queued to a thread run when it waits for them.
  - `native`, `calls`: the `Nt` and `Rtl` functions that Go and others use without `kernel32`, and
    the page at 0x7ffe0000 with the time and the version, which is read without a call.
  - `snapshot`, `sid`, `facts`: which programs run (only those WolfBridge runs itself), who is asking,
    and what the system is.
  - `crypt`: MD5, SHA-1 and SHA-256 of `advapi32`, and random numbers from WolfOS. No other algorithm,
    no keys. No certificate is trusted, as there is nobody here who could say so.
  - `sheet`, `boxes`: sheets of pages (`PropertySheet`), and lists with pictures (`ComboBoxEx32`).
  - `array`: arrays of COM, and COM's memory as an object.
  - `extra`, `link`, `wide`: the many small ones.
- Messages that are sent go past the two kinds of hooks that see them, before and after.
- An outermost window is told its size when it is first shown, as Windows does, not when it is made.

## Evidence

`real.exe` (`tests/windows/real`), for 64 and 32 bits, asks for all of this by its behaviour and
names what fails; `gui.exe` has a group for sheets and picture lists. Both run in the Windows smoke.
Digests are tested on the host with the published vectors (`user/winpe/src/digest.rs`).

The applications were run by hand in QEMU and looked at. They are not part of the repository or of CI.

## Limits

- Notepad++'s plug-ins, 7-Zip's shell extension and drag and drop between programs are untested.
- `ReadDirectoryChangesW` says that the volume cannot tell; programs look themselves.
- Property sheets are not wizards and not modeless. GDI+ is missing, so WinMerge does not start.
- `go build` was not run: only Go's formatter.
- QEMU evidence only.
