# ADR-0334: Desktop launcher

## Context

Since ADR-0332 the taskbar starts and brings up applications, one button
each, but there was no place that lists what can be started apart from
those buttons, and restarting or powering off the machine needed a typed
shell command in WolfTerminal.

## Decision

- `launcher` is a pure menu: a heading and five entries (WolfTerminal,
  WolfMonitor, WolfSettings, Restart, Power off). Up and Down move the
  selection and wrap, Enter chooses, Escape dismisses; a click on a row
  chooses it and a click on the heading does nothing. It renders itself as
  terminal output, the selected entry in inverse video.
- The taskbar gets a Wolf button at its right end (`start_x`,
  `on_start`, `draw_start`), lit while the launcher is open; application
  buttons stay where they were and their capacity ends left of it.
- The desk shows the menu in its own 22x6 terminal window right above the
  Wolf button, hidden while closed. It opens from the Wolf button or a tap
  of Left GUI (pressed and released with no key or pointer press in
  between, so Left GUI as the move modifier never opens it), takes the
  keyboard, and is drawn above every window.
- Choosing an application launches it, brings it back or focuses it, as
  its taskbar button would. Restart and Power off become the kernel's
  `Reboot` and `Poweroff` actions with the same serial evidence as the
  typed commands; a choice made with the pointer is kept until the session
  takes it (`take_action`).
- Escape, a second tap, another Wolf press or a press anywhere else closes
  the launcher and gives the keyboard back to where it was, or to the
  topmost shown application; Alt-Tab or any other focus move closes it.
- The session reports `WOLFOS_DESKTOP_LAUNCHER state=open|closed`. The
  QEMU desktop-session smoke opens it with a Left GUI tap, launches
  WolfSettings from it, opens it with the Wolf button (screendump: menu
  and lit button), and closes it with Escape.

## Consequences

- The status bar's hint names the launcher.
- Power off and Restart from the launcher take effect without a
  confirmation, as the typed commands do.
- Evidence is host tests and QEMU only; nothing here is validated on
  physical hardware.
