# ADR-0518: Windows programs with windows

## Context

WolfBridge (ADR-0515) ran console programs. Most Windows programs have windows,
controls from the system's own libraries, dialogs, and settings in a registry.

## Decision

- **All of it is in `win`,** in the program's own process: user32, gdi32,
  comctl32, comdlg32, shell32, shlwapi, ole32, oleaut32, imm32, uxtheme and
  version, in Rust. The kernel still knows nothing of Windows. What can be
  decided without a system (drawing, resources, the registry's text, paths, INI
  files, version records) is in `user/winpe` and tested on the host.
- **One WolfOS window for each top window.** Its frame, title and buttons are
  WolfOS's; menus, controls and everything in it are drawn by `win` into the
  window's surface. Letters come from WolfOS's fonts (ADR-0517), and controls
  have WolfOS's own plain look: no pictures or fonts of Windows are in it.
- **Messages** go as Windows has them: a queue for each thread, `SendMessage`
  across threads, painting and timers last, hooks and accelerators, loops of
  their own for menus, dialogs and dragging.
- **The registry is `C:\registry.txt`,** text a person can read. Programs write
  `HKEY_CURRENT_USER`; what the machine says of itself can be read only.
- **Libraries a program loads late** may be missing until they are called, as on
  Windows; the program's own code then says so.
- **Nothing is pretended**, as in ADR-0515. There is no printer, no notification
  area, no theme, no COM class: programs get Windows' own errors for them.
  Another process's memory, threads and windows cannot be reached. No privilege
  is given.
- **The right to executable pages** belongs to `win` as it came with the kernel.
  Until now a program file only had to have its name.

## Evidence

- `cargo test -p wolfos-winpe`.
- `make desktop-windows-smoke`, on one processor and on two. `gui.exe`, built from
  `tests/windows/gui`, checks drawing, windows, menus, controls, dialogs, common
  controls, the registry, INI files, paths, versions and streams. Then keys and a
  mouse use its window: typing, accelerators, a menu by keys, a menu of the right
  button, a dialog, a message box and the box that opens files. What it says has
  to be exactly what was done, and its picture has to be on the screen.
- The published Notepad2-mod 4.2.25 (SHA-256 checked, run only in WolfOS): a line
  of C is typed, saved through its Save As, read back from the disk, and opened
  again in the colours of the language.
- By hand, not in CI: WinSpy++, whose window finder, six pages, lists and tree
  work.

## Limits

- Four windows at once for all programs, WolfOS's limit.
- One font family, no shaping of letters (Arabic, Indic scripts), no input
  methods. `ToUnicode` knows the last key or a US layout.
- Of the clipboard only text leaves the process (ADR-0553). Nothing can be dropped from outside.
- No beep, no pointer shapes, no drawing on the screen itself, no layered
  windows, no whole-system hooks.
- Lists and trees are complete enough for the programs above; toolbars that a
  person customizes, version records in ANSI and grouped lists are not there.
- Two programs that write the registry in the same moment: the last one wins.
- The checks were not run on Windows itself.
