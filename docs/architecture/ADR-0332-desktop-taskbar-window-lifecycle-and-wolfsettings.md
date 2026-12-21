# ADR-0332: Desktop taskbar, window lifecycle and WolfSettings

## Context

ADR-0329 framed the desktop's windows and let them be moved and switched
with Alt-Tab, but every application was always running and always shown.
There was no way to put a window away, close an application or start one,
and nothing on screen listed what was running. Settings such as the
keyboard layout could only be changed by a shell command.

## Decision

- The compositor can hide a window and show it again (`set_hidden`): a
  hidden window keeps its place in the stack and its image, is neither
  drawn nor hit, does not cover what is under it, and gives up the focus;
  focusing it is refused.
- Each frame's title bar has a minimise and a close button at its right
  end (`window_frame::part`); the title text stops before them. A press on
  minimise hides the application; on close it hides it and drops its
  state, so it starts afresh when launched again (WolfShell gets a new
  session, WolfSettings returns to its first row).
- The taskbar (`taskbar`) is a 20-pixel bar along the bottom with one
  button per application, drawn by state: focused, open, minimised (in
  brackets) and closed (outlined). A press launches a closed application,
  brings back a minimised one, focuses an open one and minimises the
  focused one. The taskbar stays above every window, and windows are
  placed in the area between the status bar and the taskbar.
- When the focused application is hidden, the focus goes to the topmost
  application still shown. Alt-Tab skips minimised and closed ones.
- WolfSettings (`wolf_settings`) is a third application, closed at boot:
  Up and Down choose a setting, Left, Right, Enter and Space change it.
  The keyboard layout applies at once to every window, the status bar and
  WolfSettings itself; the pointer speed (1x, 2x, 3x) multiplies mouse
  motion. The shell's `layout` command and WolfSettings share one path.
- The desktop session reports launches, minimises and closes
  (`WOLFOS_DESKTOP_WINDOW`), layout changes (`WOLFOS_DESKTOP_LAYOUT`) and
  pointer speed changes (`WOLFOS_DESKTOP_POINTER_SPEED`) on serial, and
  READY gives WolfSettings' corner.

## Evidence

- Host tests: compositor hiding (1), frame buttons and hit parts (2 new),
  taskbar drawing and presses (4), WolfSettings keys and text (3), and
  desk tests for the taskbar's states and launch, minimise and restore,
  close and a fresh relaunch, and WolfSettings changing the layout and the
  pointer speed.
- QEMU (the desktop session P0 step): after the ADR-0328 to ADR-0331
  checks, the taskbar must launch WolfSettings (a screendump must show it
  active and its button focused), its keys must switch the layout to US
  and the pointer speed to 2x and back, its close button must close it,
  and WolfMonitor's taskbar button must focus, minimise and restore it.
- Emulator evidence only: QEMU's i8042, PS/2 mouse and std VGA.

## Not decided here

- Maximising and resizing: a WolfTerminal's grid has a fixed size, so
  resizing needs a terminal whose rows and columns change at run time.
- WolfFiles, which needs WolfFS mounted in the normal boot (another
  session's area), and a launcher menu beyond the taskbar's buttons.
