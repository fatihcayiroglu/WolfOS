# ADR-0407: Bounded logical desktop with physical framebuffer presentation

The normal WolfDesktop now has a 1280x720 maximum logical canvas,
independent of the physical framebuffer. The height fits the terminal's
existing 64-row dirty mask. Native smaller modes stay usable; preserve
the established 1024x768 and 1280x800 boot modes' centered 800x600
compatibility contract. The latter is also the default in newer QEMU
firmware; the old desktop session uses unscaled pixel assertions.
For larger modes choose an aspect-fit logical canvas, preserving the
640x480 minimum; unusual aspect ratios use the necessary letterbox.
The 16:9 canvas fills standard 720p, 1080p, QHD, 4K, 5K and 8K outputs
without stretching. It uses nearest-neighbor scaling, not new physical
resolution modes or vector-font rendering. This is bounded logical UI
space, not a claim of 8K native-resolution application drawing.

Damage rectangles use ceil-scaled boundaries exactly matching the
inverse floor pixel transform. The boot framebuffer copy and cursor
use that transform together, with one divide per row and a column
remainder accumulator; untouched borders are filled once. Check the
framebuffer pitch, alignment and total address extent before writes.
No graphics API dependency, driver changes or production DMA.

QEMU 10.0.13 normal boot, std VGA with 64 MiB video memory, Limine
requested modes: 640x480, 800x600, 1920x1080 and 3840x2160 all passed an exact pixel-grid
reconstruction, taskbar edges and WolfTerminal text check. Keep those
checks alongside the existing desktop-session gate, plus the previous
keyboard/mouse/application acceptance. The 8K normal-boot request
fell back at firmware to 1024x768 and the validator correctly failed;
the independent 8K VirtIO scanout and the 8K viewport host transform
are verified, not an 8K normal boot. UEFI VirtIO also fell back at 4K;
the successful normal 4K test uses BIOS VGA. Physical hardware remains
unverified. All 52 desktop host tests, 3 viewport model tests, 2
validator tests and the normal kernel 32 KiB stack cap passed locally.

The expanded desktop session on QEMU 10.0.13 passed the pointer, frames,
Unicode, settings, launcher, file/editor and first two process checks
at its default 1280x800 firmware mode. The later SMP spin/count check
saw both processes exit -1 before the explicit kill; the complete session
failed. This is not a successful P0 or a diagnosed scheduler failure.

A focused replay of the same hello/fault/spin/count workload on the
unchanged main checkpoint d043627, using the same QEMU 10.0.13 and
toolchain, also reproduced spin exiting -1 before explicit kill
(100 AP busy ticks). Count exited successfully on that replay. This
establishes the premature-spin-exit symptom on the baseline, but
does not explain the cause or prove the branch's count failure is the
same problem. Keep the full desktop acceptance blocked.
