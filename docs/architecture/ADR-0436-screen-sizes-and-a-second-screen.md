# ADR-0436: Screen sizes at run time and a second screen

## Decision

- The normal desktop changes its screen's size while it runs: `resolution
  1920x1080` in WolfTerminal, or a row of WolfSettings. 640x480, 800x600,
  1024x768, 1280x720, 1280x800, 1920x1080, 2560x1440, 3840x2160 and 7680x4320
  are offered, as far as the adapter's memory holds them.
- A new size is on trial for 15 seconds. The status bar counts them down; Enter
  keeps the size and Esc takes it back. With no answer it goes back by itself,
  also while input keeps coming, so a size nobody can read needs no action. The
  Enter that ran the command does not confirm it. Only a kept size is written to
  `settings.conf` and used by the next start, if the screen offers it.
- A second adapter is a second screen to the right of the first: one desktop
  across both, which the pointer and windows cross. The bars stay on the first;
  a window is maximised on the screen it is on; and when a screen goes, its
  windows come back to the first. `resolution 2 1280x720` and `resolution 2 off`
  set it. The layout is `display_layout`'s, which until now only tests used.
- The adapters are the Bochs ones, PCI 1234:1111, which only emulators have.
  They take a size through a few registers in one BAR and pixels in another, so
  nothing here uses DMA, and normal boot may use them without an IOMMU. Every
  register is read back after a change; an adapter that shows anything else is
  set back at once. The kernel maps a BAR only if the firmware enabled it and it
  overlaps no memory, and writes nothing to PCI configuration space.
- On any other display the desktop keeps the framebuffer and the size that
  Limine gave it, and `resolution` says so.

`display_mode_transaction` is not used: its catalog offers only sizes a host
has attested to, which a running desktop cannot ask for.

## Evidence

Host tests run the register sequence against a model of the adapter, one that
refuses a size among them, and the desktop with one and two screens: trial,
timeout, Esc, a refusing adapter, windows and pointer across both, and the
settings kept. `make desktop-session-smoke` boots normal WolfOS on QEMU with
two adapters, lets a size time out while the mouse moves, sets and confirms all
nine sizes and checks every pixel of each, moves the pointer to the second
screen, resizes it and switches it off. A second boot has a VirtIO screen, whose
size stays, beside a `bochs-display`.

## Limits

- No real graphics card changes its size: that needs a driver for it, which
  WolfOS does not have.
- Two screens, side by side, with a canvas of at most 1920x1080 each. The canvas
  of both costs 8 MiB more memory.
- An adapter added or removed while the desktop runs is not noticed.
- Refresh rates are not chosen; these adapters have none.
