# ADR-0466: A first real graphics family, and windows that move with their pixels

## Context

WolfGPU chose between backends (ADR-0394) of which none drove a graphics
card. Every change of the desktop was painted by the CPU: a window dragged
over a 4K screen was painted again at each step, and so was the whole screen
whenever the magnifier followed the pointer. Nothing waited for the screen's
refresh. No physical graphics card is at hand (ADR-0387), and a card that
fetches its commands by DMA may not run without a proven IOMMU domain.

## Decision

- **ATI's Rage 128 Pro and Radeon RV100** come first. Their registers are
  publicly documented, their 2D engines take every command through registers,
  with no command stream in the machine's memory, and QEMU models them.
- **No DMA.** The driver turns the card's bus mastering and interrupt off
  before anything else and only reaches its registers and its own memory.
- **A card is proven before use.** The engine fills and copies a small
  picture, overlapping, and the driver reads it back. One that fails, or is
  not of the two families, leaves the desktop as it was: painted by the CPU.
- **Only a card that was tried is driven.** Today that is QEMU's, by its
  subsystem numbers. A physical one is named in the log
  (`WOLFOS_GPU_LEFT reason=untried_hardware`) and left as the firmware set it.
- **Every rectangle is checked** against the surface it is in before a
  register is written, and every wait ends. An engine that does not answer is
  reset, proven again and its screen painted anew; after four resets the CPU
  goes on alone.
- **Pictures are shown whole.** With room for two, the desktop is painted
  beside the picture shown, and what changed is copied to it once a refresh,
  in the vertical blank. Without a refresh in five ticks it is copied anyway.
- **A window that moves keeps its pixels.** The compositor says which
  rectangle moved and which places have to be painted; the engine, or for
  QEMU's standard adapter the CPU, moves the rest. The same serves a
  magnified screen that shows another part. Only whole pixels, on a screen
  that is not turned. A framebuffer nobody knows is still only written:
  reading a real card's memory is slow.
- **What a screen could do** is read from its EDID: the refresh rate it
  prefers, its range, a varying refresh (HDMI's, FreeSync, Adaptive-Sync) and
  HDR's curves and brightness. `gpu` in WolfTerminal tells it, and says that
  neither VRR nor HDR is used.
- **WolfGFX's triangles** are walked along their rows instead of worked out
  pixel by pixel. The pixels are the same; the definition stays in the tests
  and is what they are compared with.

## Evidence

Host tests: `ati_2d` against a model of the engine that hangs, forgets or
lies; `display_features`; the compositor's moves against painting everything,
at random; `wolfgfx` against its definition with 18,000 random triangles.

In QEMU `scripts/qemu_wolfgpu_ati_smoke.py` drags a window over others and off
the screen at 100% and 150% and lets the magnifier follow the pointer. What
the engine moved, and what the CPU moved, equals a screen that is only
painted, pixel by pixel; so do four sizes from 640x480 to 3840x2160.

Time the CPU spent showing changes, QEMU TCG on one host, 3840x2160:

| | before | standard VGA | Rage 128 |
|---|---|---|---|
| a window dragged 40 steps | 413 ms | 108 ms | 115 ms |
| the magnifier moved 60 times | 892 ms | 390 ms | 377 ms |

A triangle over 119,000 pixels, compiled for the host: 4.6 to 0.8 ms, in
perspective 4.6 to 2.0 ms.

## Limits

- QEMU does what these cards are told at once and shows any size. No physical
  card was tried, and recovery from a hung engine is a host test only.
- The driver sets a picture's size, not a monitor's clock: a real card needs
  its PLL and a monitor's timings set, and its EDID read over I2C.
- These cards count 4095 rows at most, and the RV100 4080 pixels across, so
  8K stays with other adapters.
- Programs, text and 3D are still drawn by the CPU. No 3D engine or shader of
  a card is driven.
- The refresh rate cannot be chosen, and VRR and HDR need a card that sends
  such a signal.
