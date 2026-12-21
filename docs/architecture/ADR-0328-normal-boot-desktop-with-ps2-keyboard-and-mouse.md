# ADR-0328: The normal boot ends in the desktop, with the PS/2 keyboard and mouse

## Context

WolfTerminal, the compositor, desktop input routing, the US and Turkish Q
keyboard layouts and the PS/2 scan-code translation were host-tested and
proven in QEMU only inside feature flavors (the scripted terminal scene,
the live PS/2 and USB desktop terminal smokes). The normal
kernel, the one `make run` boots, printed `WOLFOS_BOOT_OK` and halted. The
seven modules behind the desktop carried module-wide `allow(dead_code)`
with the note "host-tested, no caller yet", and the PMM and compositor
code they reach looked live only because of those allowances.

There was no PS/2 mouse support at all, and no command shell on the
framebuffer: the only shell was the COM1 diagnostic one.

## Decision

### The normal flavor ends in the desktop

- `build.rs` sets `cfg(wolfos_desktop)` exactly when the kernel is built
  without features (the normal flavor). Every feature flavor keeps its own
  ending; the desktop never runs after a smoke, the COM1 shell or a demo.
- After `WOLFOS_BOOT_OK` the kernel reads the FADT and `\_S5` once (the
  same `power_plan` the COM1 shell uses) and calls `desktop_session::run`.
- The desktop (`terminal_window::desk`) is a status bar and a 100x40
  WolfTerminal window, composed into an 800x600 buffer at most and shown
  centred in the Limine framebuffer. A smaller screen than 640x480 or a
  pixel format other than x8r8g8b8 prints `WOLFOS_DESKTOP_UNAVAILABLE`
  and halts as before.
- The terminal runs WolfShell (`desktop_shell`): line editing with
  UTF-8 aware Backspace, Ctrl-C and Ctrl-L, and the commands help,
  about, cpu, pci, mem, status, clear, layout tr / layout us, halt,
  poweroff and reboot. The words and their matching are the COM1 shell's
  own (`shell_command`); overlong lines take its `TooLong` path. Power
  actions use the boot-time plan and say why when there is none.
- The status bar shows the layout, the CPU count, free memory and the
  display mode, and is refreshed after each command.

### Input

- Keyboard: PIC IRQ1 as in the PS/2 smokes, scan code set 1 to HID usages
  (`ps2_set1_hid`), routed by the compositor to the focused window, Turkish
  Q by default.
- Mouse: `ps2_mouse` turns the i8042 auxiliary port on (keyboard held
  off meanwhile; mode byte read, auxiliary IRQ enabled; mouse defaults,
  then data reporting, each acknowledged), with every wait bounded and the
  port turned back off on any failure. Encodings come from QEMU v8.2.2
  `hw/input/pckbd.c`, `hw/input/ps2.c`, `include/hw/input/ps2.h` and Linux
  v6.12 `include/linux/i8042.h` and `drivers/input/mouse/psmouse-base.c`,
  added to the refs folder with their checksums. A FADT of revision 3 or
  later that clears the 8042 boot flag skips the probe.
- IRQ12 arrives through the slave PIC at vector 0x2c; the master unmasks
  IRQ1 and the cascade only. Both handlers drain one byte from either
  port into that port's own bounded queue (`read_either_checked`), so a
  mouse byte seen by IRQ1 is kept, not discarded. A parity or timeout
  error, or a full queue, stops only that port's session
  (`WOLFOS_DESKTOP_INPUT_LOST`), as the existing queue's fail-closed rule
  requires.
- Three-byte packets (bit 3 resynchronisation, nine-bit signed motion, Y
  inverted for the screen, overflowed motion dropped but buttons kept)
  become relative pointer moves and button changes. A press focuses and
  raises a window; Left GUI held while dragging moves it.
- The arrow (`desktop_cursor`) is drawn over the composed pixels when they
  are copied to the framebuffer, never into the compositor, so a move
  repaints only the arrow's old and new areas.

### Warnings

- `terminal`, `terminal_render`, `terminal_keys`, `desktop_input`,
  `hid_keymap`, `ps2_set1_hid` and `terminal_window` are compiled only
  for the desktop and for the terminal flavors that use them, instead of
  into every kernel. Their module-wide `allow(dead_code)` no longer
  applies to the normal kernel; it remains only for those flavors, which
  use part of each module, exactly as before.
- `compositor` and `gfx_raster` are compiled only for the desktop and the
  graphics flavors that draw with them. Inside them, depth testing,
  culling, repeat wrapping, perspective and untextured draws, the scripted
  scenes and shared (read-only) windows are compiled for the host tests
  and the flavors that use them; the compositor's edit path asks the
  image whether it is editable.
- What only host tests use is `cfg(test)`; `ps2_keyboard`'s polling
  decoder is not compiled into the desktop build; the FADT 8042 query is
  compiled for tests and the desktop only.
- The warning audit's 27 configurations show no new diagnostic. Forced
  `dead_code` in the normal kernel goes from 428 to 192, and every other
  configuration drops by 218. Visible warnings stay equal to main in all
  157 single-feature builds, and the normal kernel has none.

## Evidence

- Host tests: `desktop_shell` (15), `desk` (11), `ps2_mouse` (5),
  `desktop_cursor` (4), the FADT 8042 flag, and the either-port byte
  classification.
- QEMU (`make desktop-session-smoke`, a P0 step): the normal ISO on q35;
  over QMP the script types `mem`, clicks the status bar and the
  terminal, drags the terminal with Left GUI, takes a screendump that must
  show the arrow at the pointer and the background where the terminal was,
  then types `poweroff`. The kernel must report balanced IRQ and EOI counts
  for both ports with nothing dropped, and QEMU must stop with one
  guest-shutdown.
- This is emulator evidence only: QEMU's i8042, PS/2 mouse and std VGA.
  No physical keyboard controller, mouse or display has been tested.

## Not decided here

- USB keyboards and mice on the normal boot (the xHCI path is still a
  flavor), the wheel (the mouse stays in its three-byte mode), and
  scrollback.
- Running user programs in the terminal: WolfShell is a kernel shell with
  no file system, processes or network.
