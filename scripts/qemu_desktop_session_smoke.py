#!/usr/bin/env python3
"""The normal WolfOS boot's desktop, used through QEMU's PS/2 keyboard and
mouse (ADR-0328).

The normal ISO (no features) ends its boot in the desktop. Over QMP this
script presses real i8042 keys and moves and clicks the emulated PS/2
mouse, never writing to serial:

1. types `mem`; edits a mistyped `cpu` using Left and Delete; completes
   `help` with Tab after rejecting ambiguous `h`; recalls it with Up; restores a typed `pci` draft
   with Up then Down; clears the display and runs `font`; each must run
   the exact expected command;
2. clicks the status bar, then the terminal: focus must move to the bar
   and back;
3. holds Left GUI and drags the terminal 40 pixels left and 16 up: the
   kernel must report the window at its new corner;
4. takes a QMP screendump: the arrow must be drawn at the pointer, the
   terminal's old corner must show the desktop background, and the
   framebuffer around the desktop too; the five Unicode sample glyphs
   must have the expected foreground/background pixels;
5. Alt-Tab focuses WolfMonitor; a drag on its title bar moves it with its
   frame; a second screendump must show WolfMonitor's title bar active at
   its new place, the terminal's inactive and the background where
   WolfMonitor was; Alt-Tab returns to the terminal;
6. the taskbar launches WolfSettings (a screendump must show it active
   and its button focused); Right, Down Right and Left switch the layout
   to US and the pointer speed to 2x and back, each change written to
   settings.conf on the WolfFS volume (ADR-0336); its close button closes it;
   WolfMonitor's taskbar button focuses, minimises and restores it;
7. WolfTerminal's maximise button fills the work area (a screendump must
   show its frame active at the work area's corner, its content reaching
   the bottom-right and the taskbar still on top); pressed again it goes
   back; a drag on its grip strip shrinks it to 80x34 (ADR-0333);
8. a tap of Left GUI opens the launcher; Down Down Enter launches
   WolfSettings from it; the taskbar's Wolf button opens it again (a
   screendump must show the menu and the lit button); Escape closes it;
   (ADR-0334); WolfFiles' taskbar button opens it on its WolfFS volume
   (formatted, seeded and mounted at boot on a RAM disk: one FILES line
   before READY), Enter Down Enter reads docs/readme.txt, size and CRC
   checked by WolfFS; Backspace twice, Down twice and Delete twice delete
   hello.txt in a WolfFS transaction (ADR-0335); Up, Enter on notes/ and E
   open notes/today.txt in WolfEditor, `wolf ` typed and Ctrl+S save it
   whole in one WolfFS transaction, Escape closes it (ADR-0336); Alt-Tab
   returns to the terminal, where `mkdir box` and `cp notes/today.txt box`
   each change WolfFS (ADR-0339); `run hello` starts the built-in ELF
   program at CPL3 in its own address space: its greeting comes back
   through INT 0x80, it exits with status 0 and all 7 frames return to
   the PMM; `run fault` reads kernel memory from CPL3, takes a page fault
   and is retired the same way, and the desktop carries on (ADR-0340);
   `run spin &` starts a process that never makes a system call, and
   `run count` still prints its five lines and exits while spin runs:
   the 100 Hz PIT preempts spin; `ps` lists it and `kill` ends it, with
   its frames returned (ADR-0341); `install hello` writes the program to
   apps/hello.elf on WolfFS and `run apps/hello.elf` loads it from there;
   `install paint` and `run apps/paint.elf` load a Ring 3 program from
   WolfFS that opens a window of its own (ADR-0349) and draws its scene
   with a WolfGFX command list (ADR-0348): B draws a blue box (a
   screendump must show it) and Q closes the window; the program exits 0.
   Run again in the background, Alt-Tab back to the terminal and `kill`
   end it, and the desktop closes the window it left behind; `run heap`
   maps, protects and unmaps pages at run time and its last 33 pages and
   their table go back when it exits (ADR-0350); `run pingd &` serves
   the message port "ping" and `run ping` finds it by name, sends it its
   own unlisted port and prints the "pong" that comes back on it; each
   exits 0 and ping's port is closed for it (ADR-0351); `run cinfo wolf`
   runs the first program written in C, built with the SDK's crt0 and
   runtime: it reads a file, SEEKs it, LISTs the root and uses malloc,
   and exits 0 (ADR-0353, ADR-0354); `run ls docs` (C) and `run rinfo
   wolf` (Rust) run; `install plot` and `run apps/plot.elf` load a C
   program whose segments span pages from WolfFS (ADR-0355): it opens a
   window, draws a live chart and quits on Q; `run board &` (C) shares a
   page and `run peek` (Rust) reads it read-only, is refused write
   access, detaches and exits 0; board takes the grant back and exits 0,
   and the page goes back at its end (ADR-0357); `run cube` (Rust) turns
   a textured cube with WolfGFX's 3D commands, its depth buffer and a
   WolfIR shader (a screendump must show its lit faces) and quits on Q
   (ADR-0359); `run gallery` (Rust) makes one WolfGPU image and draws it
   three times (a screendump must show the three discs over its window's
   background) and quits on Q (ADR-0382). Every C and Rust program runs at the offset the kernel
   placed it at (ADR-0358);
9. types `poweroff` and Enter: the input counts must balance (every IRQ
   acknowledged, nothing dropped or lost) and QEMU must stop with one
   guest-shutdown.

This is emulator evidence only: QEMU's i8042, PS/2 mouse and std VGA.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import select
import socket
import subprocess
import sys
import tempfile
import time

TIMEOUT = 90.0
FORBIDDEN = (
    "WOLFOS_PANIC",
    "WOLFOS_APP_BAD_FRAME",
    "WOLFOS_DESKTOP_UNAVAILABLE",
    "WOLFOS_DESKTOP_POINTER_UNAVAILABLE",
    "WOLFOS_DESKTOP_INPUT_LOST",
    "WOLFOS_DESKTOP_ERROR",
    "WOLFOS_DESKTOP_POWEROFF_FAIL",
)
READY = re.compile(
    r"WOLFOS_DESKTOP_READY width=(\d+) height=(\d+) at=(\d+),(\d+) terminal=(\d+),(\d+) monitor=(\d+),(\d+) settings=(\d+),(\d+) "
    r"keyboard=ps2-irq1 pointer=ps2-irq12 layout=tr-q focus=terminal"
)
VIEWPORT = re.compile(
    r"WOLFOS_DESKTOP_VIEWPORT logical=(\d+)x(\d+) framebuffer=(\d+)x(\d+) "
    r"physical=(\d+),(\d+):(\d+)x(\d+) pitch=(\d+)"
)

INPUT = re.compile(
    r"WOLFOS_DESKTOP_INPUT keyboard_irqs=(\d+) keyboard_eois=(\d+) keyboard_dropped=(\d+) "
    r"keyboard_lost=([01]) mouse_irqs=(\d+) mouse_eois=(\d+) mouse_dropped=(\d+) mouse_lost=([01]) "
    r"mouse_resync=(\d+) mouse_overflow=(\d+)"
)
# The desktop's colours and the arrow, as kernel/src/terminal_window.rs and
# kernel/src/desktop_cursor.rs define them (0xAARRGGBB without alpha).
BACKGROUND = (0x1B, 0x24, 0x33)
ARROW_OUTLINE = (0x00, 0x00, 0x00)
ARROW_FILL = (0xFF, 0xFF, 0xFF)
# The status bar is 2 rows of 10-pixel cells, 6 pixels from the top.
STATUS_Y = 14
DRAG = (-40, -16)
# WolfMonitor is dragged by its title bar (ADR-0329).
MONITOR_DRAG = (-120, 340)
# Frames: the content sits 1 pixel right of and 16 below its frame's corner.
FRAME_OFFSET = (1, 16)
FRAME_SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "window_frame.rs"
TASKBAR_SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "taskbar.rs"
# Taskbar geometry (ADR-0332): 20 pixels tall at the bottom, 112-pixel
# buttons 4 apart from x=4, in WolfTerminal, WolfMonitor, WolfSettings order.
TASKBAR_H = 20
TASKBAR_BUTTON = (4, 116)
# The close button's middle, from a frame's right edge and top.
CLOSE_FROM_RIGHT = 9
CLOSE_Y = 6
# Resizable frames (ADR-0333): maximise left of close, a 5-pixel grip
# strip along the bottom; the work area starts 32 pixels down.
MAXIMIZE_FROM_RIGHT = CLOSE_FROM_RIGHT + 14
GRIP = 5
BELOW_STATUS = 32
CELL = (6, 10)
TERMINAL_GRID = (100, 40)
MAX_GRID = (1706, 568)
# A grip drag of 120 left and 55 up: 20 columns and 5.5 rows fewer.
GRIP_DRAG = (-120, -55)
GRIP_GRID = (80, 34)
# The terminal's background: WolfTerminal's palette entry 0.
TERMINAL_BG = (0, 0, 0)
# The launcher (ADR-0334): the Wolf button, 52 wide, 4 from the bar's
# right end; the menu, 22x6 cells, right above it with its right edge at
# the button's; the selected entry in inverse video (palette entry 7).
START_W = 52
LAUNCHER_SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "launcher.rs"


def launcher_entries(source: str) -> int:
    """How many entries the launcher menu has, read from the Rust source."""
    found = re.findall(r"^pub const ENTRIES: \[\(&\[u8\], Entry\); (\d+)\] = \[", source, re.MULTILINE)
    if len(found) != 1:
        raise ValueError("launcher entries not published exactly once")
    return int(found[0])


# A heading row, then one row per entry.
# Its frame, around the menu itself.
LAUNCHER_MARGIN = 4
LAUNCHER_SIZE = (22 * 6, (1 + launcher_entries(LAUNCHER_SOURCE.read_text())) * 10)
SELECTED = (0xAA, 0xAA, 0xAA)


WOLF_FILES_SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "wolf_files.rs"
FILES_LINE = re.compile(r"^WOLFOS_DESKTOP_FILES volume=wolffs storage=ram generation=(\d+) files=(\d+) free_kib=(\d+)$")


def seeded_size(source: str, path: str) -> int:
    """The size of a file WolfFiles seeds, read from the Rust source."""
    found = re.findall(r'\(\s*"' + re.escape(path) + r'",\s*Some\(b"((?:[^"\\]|\\.)*)"\)', source)
    if len(found) != 1:
        raise ValueError(f"{path} not seeded exactly once")
    return len(found[0].encode().decode("unicode_escape").encode("latin-1"))


# `mkdir box` and `cp notes/today.txt box` typed in the terminal.
FILE_COMMANDS = (
    ("m", "k", "d", "i", "r", "spc", "b", "o", "x", "ret"),
    ("c", "p", "spc", "n", "o", "t", "e", "s", "slash", "t", "o", "d", "a", "y", "dot", "t", "x", "t", "spc", "b", "o", "x", "ret"),
)

# `run hello`, `run fault`, `run spin &`, `run count`, `ps` and `kill 3`
# typed in the terminal (ADR-0340, ADR-0341), then `install hello`,
# `run apps/hello.elf`, `run reader` (ADR-0343) and
# `run reader notes/today.txt` (ADR-0344) and `run note hello wolf`
# (ADR-0345). "&" is Shift+7 on the US layout.
AMP = "shift-7"
RUN_COMMANDS = (
    ("r", "u", "n", "spc", "h", "e", "l", "l", "o", "ret"),
    ("r", "u", "n", "spc", "f", "a", "u", "l", "t", "ret"),
    ("r", "u", "n", "spc", "s", "p", "i", "n", "spc", AMP, "ret"),
    ("r", "u", "n", "spc", "c", "o", "u", "n", "t", "ret"),
    ("p", "s", "ret"),
    ("k", "i", "l", "l", "spc", "3", "ret"),
    ("i", "n", "s", "t", "a", "l", "l", "spc", "h", "e", "l", "l", "o", "ret"),
    ("r", "u", "n", "spc", "a", "p", "p", "s", "slash", "h", "e", "l", "l", "o", "dot", "e", "l", "f", "ret"),
    ("r", "u", "n", "spc", "r", "e", "a", "d", "e", "r", "ret"),
    ("r", "u", "n", "spc", "r", "e", "a", "d", "e", "r", "spc",
     "n", "o", "t", "e", "s", "slash", "t", "o", "d", "a", "y", "dot", "t", "x", "t", "ret"),
    ("r", "u", "n", "spc", "n", "o", "t", "e", "spc", "h", "e", "l", "l", "o", "spc", "w", "o", "l", "f", "ret"),
    # Typed after `ps`, while spin runs (ADR-0346).
    ("n", "i", "c", "e", "spc", "3", "spc", "h", "i", "g", "h", "ret"),
)
# `install paint`, `run apps/paint.elf`, `run apps/paint.elf &` and
# `kill 10` (ADR-0349).
PAINT_ELF = ("a", "p", "p", "s", "slash", "p", "a", "i", "n", "t", "dot", "e", "l", "f")
PAINT_COMMANDS = (
    ("i", "n", "s", "t", "a", "l", "l", "spc", "p", "a", "i", "n", "t", "ret"),
    ("r", "u", "n", "spc") + PAINT_ELF + ("ret",),
    ("r", "u", "n", "spc") + PAINT_ELF + ("spc", AMP, "ret"),
    ("k", "i", "l", "l", "spc", "1", "0", "ret"),
)
# `run heap` (ADR-0350, ADR-0438): MAP, MAP, PROTECT, OPEN, two READs, two
# UNMAPs, two MAPs, MEM_LIMIT, a MAP of 16 MiB until none fits (a quarter of 512
# MiB, ADR-0561: five more and the one refused), PROTECT, READ, CLOSE, a PUTC per
# byte of "heap ok\n", EXIT. It leaves six times 16 MiB and a page mapped; with
# their 49 tables and each one's record, 24675 frames go back.
HEAP_COMMAND = ("r", "u", "n", "spc", "h", "e", "a", "p", "ret")
HEAP_RUN = ("heap", 11, 0, 20 + len("heap ok\n") + 1)
C_AND_RUST = ("14", "15", "16", "17", "18", "19", "20", "21")
MEMORY = re.compile(r"WOLFOS_DESKTOP_MEMORY free_frames=(\d+) volume_free_kib=(\d+)")
HEAP_FREED = "WOLFOS_APP_HEAP_FREED pid=11 frames=24675"
# `run pingd &` and `run ping` (ADR-0351). pingd: CREATE, a RECEIVE that
# waits, SEND, CLOSE, EXIT, plus a RECEIVE for each wait that ran out.
# ping: CREATE, a LOOKUP (and a SLEEP and LOOKUP more while pingd has no
# port yet), SEND, RECEIVE, PUTC for "pong" and a newline, EXIT.
PORT_COMMANDS = (
    ("r", "u", "n", "spc", "p", "i", "n", "g", "d", "spc", AMP, "ret"),
    ("r", "u", "n", "spc", "p", "i", "n", "g", "ret"),
)
PINGD_CALLS = 5
PING_CALLS = 1 + 1 + 1 + 1 + 5 + 1
PORTS_CLOSED = "WOLFOS_APP_PORTS_CLOSED pid=13 ports=1"
# `run cinfo wolf` (ADR-0353): its lines are PUTC calls a byte, and the
# root's listing changes as the smoke goes; at the least its first line
# (32 bytes), GETPID, OPEN, two READs, two SEEKs, CLOSE, two LISTs, MAP,
# UNMAP and EXIT.
CINFO_COMMAND = ("r", "u", "n", "spc", "c", "i", "n", "f", "o", "spc", "w", "o", "l", "f", "ret")
CINFO_CALLS = 32 + 12
# `run ls docs`, `run rinfo wolf`, `install plot` and `run apps/plot.elf`
# (ADR-0353, ADR-0355, ADR-0356): at the least their first lines a byte a
# PUTC, their LISTs and EXIT; plot opens, draws, reads Q, closes its window.
LS_COMMAND = ("r", "u", "n", "spc", "l", "s", "spc", "d", "o", "c", "s", "ret")
RINFO_COMMAND = ("r", "u", "n", "spc", "r", "i", "n", "f", "o", "spc", "w", "o", "l", "f", "ret")
PLOT_COMMANDS = (
    ("i", "n", "s", "t", "a", "l", "l", "spc", "p", "l", "o", "t", "ret"),
    ("r", "u", "n", "spc", "a", "p", "p", "s", "slash", "p", "l", "o", "t", "dot", "e", "l", "f", "ret"),
)
LS_CALLS = len("docs:\n") + 2 + 1
RINFO_CALLS = len("rinfo: pid 16, args rinfo wolf\n") + 6
PLOT_CALLS = 1 + 1 + 2 + 1 + len("plot drew 1 frames\n") + 1
PLOT_WINDOW = "WOLFOS_APP_WINDOW pid=17 handle="
# `run board &` and `run peek` (ADR-0357): board (C) shares a page it
# writes a note in; peek (Rust) asks for it on the port "board", attaches
# it read-only, is refused write access, prints the note, detaches and
# says it is done; board takes the grant back and exits. Each leaves its
# window's table to free; the region's one page goes back at board's end.
SHARE_COMMANDS = (
    ("r", "u", "n", "spc", "b", "o", "a", "r", "d", "spc", AMP, "ret"),
    ("r", "u", "n", "spc", "p", "e", "e", "k", "ret"),
)
BOARD_CALLS = 10 + len("board: shared with pid 19, revoked\n")
PEEK_CALLS = 10 + len("peek: write access refused\n")
SHARED_FREED = "WOLFOS_APP_SHARED_FREED pid=18 frames=1"
# `run cube` (ADR-0359): a Rust program turning a textured cube with
# WolfGFX's 3D commands, depth buffer and a WolfIR shader; Q ends it.
CUBE_COMMAND = ("r", "u", "n", "spc", "c", "u", "b", "e", "ret")
CUBE_CALLS = 1 + 1 + 1 + len("cube drew 1 frames\n") + 1
CUBE_WINDOW = "WOLFOS_APP_WINDOW pid=20 handle="
# The colours its faces can show: each texel of its checkered texture
# times a face's brightness, as its shader computes them.
CUBE_TEXELS = (0x4A90D9, 0xE8E8F0)
CUBE_LIGHTS = (0xFF, 0x90, 0xD0, 0xB0, 0xE8, 0x78)
CUBE_BACKGROUND = (0x16, 0x1A, 0x24)


def cube_colours() -> dict[tuple[int, int, int], int]:
    """Each colour a lit face can show, and its face's brightness."""
    shade = lambda texel, light, shift: ((texel >> shift) & 0xFF) * light >> 8
    return {tuple(shade(t, light, s) for s in (16, 8, 0)): light for t in CUBE_TEXELS for light in CUBE_LIGHTS}


# `run gallery` (ADR-0382): a Rust program that keeps one 32x32 image in
# WolfGPU and draws it three times a frame; Q ends it.
GALLERY_COMMAND = ("r", "u", "n", "spc", "g", "a", "l", "l", "e", "r", "y", "ret")
# CREATE, IMAGE_CREATE, one IMAGE_WRITE, a DRAW and an EVENT, the image's
# and the window's DESTROY, a PUTC per byte of its line, EXIT.
GALLERY_CALLS = 1 + 1 + 1 + 1 + 1 + 2 + len("gallery drew 1 frames\n") + 1
GALLERY_WINDOW = "WOLFOS_APP_WINDOW pid=21 handle="
GALLERY_DISC = (0xD9, 0x90, 0x4A)
GALLERY_RING = (0xF0, 0xF0, 0xF0)
GALLERY_BACKGROUND = (0x10, 0x30, 0x40)


def check_gallery_screen(image: bytes, r: "Ready") -> str:
    """gallery's window on top: its background, and three discs drawn from
    the one image, each orange inside a white ring, whose clear corners show
    the background."""
    width, height, pixels = ppm(image)
    if width < r.x0 + r.width or height < r.y0 + r.height:
        raise ValueError("screendump smaller than the desktop")
    colours = [tuple(pixels[i:i + 3]) for i in range(0, len(pixels), 3)]
    disc, ring, background = (colours.count(GALLERY_DISC), colours.count(GALLERY_RING),
                              colours.count(GALLERY_BACKGROUND))
    # Each disc covers about 380 pixels and its ring about 230.
    if not (3 * 300 <= disc <= 3 * 460) or ring < 3 * 150 or background < 240 * 160 // 2:
        raise ValueError(f"gallery not shown: disc {disc}, ring {ring}, background {background} pixels")
    return f"screendump: gallery's three discs from one image ({disc} disc, {ring} ring pixels)"


def check_cube_screen(image: bytes, r: "Ready") -> str:
    """cube's window on top: its background, and textured faces lit at two
    brightnesses or more, as only its depth-tested, shaded triangles make."""
    width, height, pixels = ppm(image)
    if width < r.x0 + r.width or height < r.y0 + r.height:
        raise ValueError("screendump smaller than the desktop")
    lit = cube_colours()
    colours = [tuple(pixels[i:i + 3]) for i in range(0, len(pixels), 3)]
    faces: dict[int, int] = {}
    for colour in colours:
        if colour in lit:
            faces[lit[colour]] = faces.get(lit[colour], 0) + 1
    background = colours.count(CUBE_BACKGROUND)
    seen = {light: n for light, n in faces.items() if n >= 50}
    if sum(faces.values()) < 800 or len(seen) < 2 or background < 240 * 100:
        raise ValueError(f"cube not shown: face pixels {faces}, {background} background pixels")
    return f"screendump: cube's textured faces at {len(seen)} brightnesses ({sum(faces.values())} pixels)"
# paint's window (user/apps/paint.S): 240x160, its box colour and its
# title strip, as RGB.
PAINT_WINDOW = "WOLFOS_APP_WINDOW pid={pid} handle={handle} width=240 height=160 title=Paint"
PAINT_BLUE = (0x2A, 0x6F, 0xDB)
PAINT_STRIP = (0x2B, 0x32, 0x45)
# paint's first run, at the least: CREATE, DRAW, the FOCUS event, B down,
# its box, B up, Q down, DESTROY, a PUTC per byte of its line, EXIT. A
# wait that runs out adds a call each time.
PAINT_TEXT = "paint drew 1 boxes\n"
PAINT_CALLS = 8 + len(PAINT_TEXT) + 1
# note's run: CREATE, a WRITE per word and one after it, CLOSE, the
# refused CREATE, OPEN, a READ with the text and one at the end, PUTC each
# byte, CLOSE, EXIT.
NOTE_TEXT = "hello wolf\n"
NOTE_RUN = ("note", 8, 0, 1 + 2 * 2 + 1 + 1 + 1 + 2 + len(NOTE_TEXT) + 1 + 1)
NOTE_SAVED = f"WOLFOS_APP_SAVED pid=8 path=data/note/note.txt bytes={len(NOTE_TEXT)}"
# What the programs print (user/apps/*.S): one PUTC call a byte.
HELLO_TEXT = "Hello from a Ring 3 WolfOS app!\n"
FAULT_TEXT = "Reading kernel memory from Ring 3...\n"
COUNT_TEXT = "".join(f"count {i}\n" for i in range(1, 6))
# System calls each run makes: hello ID + ADD + PUTC each byte + EXIT;
# fault PUTC each byte, then its page fault; count GETPID + PUTC each
# byte + 5 SLEEPs + EXIT; spin none; reader OPEN, a READ per 64 bytes
# and one at the end, PUTC each byte, CLOSE, two OPENs, a READ, EXIT.
RUNS = (
    ("hello", 1, 0, len(HELLO_TEXT) + 3),
    ("fault", 2, -1, len(FAULT_TEXT)),
    ("count", 4, 0, 1 + len(COUNT_TEXT) + 5 + 1),
    ("spin", 3, -9, 0),
    ("hello", 5, 0, len(HELLO_TEXT) + 3),
)
# reader's run depends on docs/readme.txt's seeded size: see reader_run().
APP_EXIT = re.compile(
    r"WOLFOS_APP_EXIT name=(hello|fault|count|spin|reader|note|paint|heap|pingd|ping|cinfo|ls|rinfo|plot|board|peek|cube|gallery|today) pid=(\d+) exit=(-?\d+) cpl3=1 own_cr3=1 preemptive=1 "
    r"syscalls=(\d+) ticks=(\d+) frames_freed=(\d+) pmm_no_leak=1"
)
APP_SPAWN = re.compile(r"WOLFOS_APP_SPAWN name=(hello|fault|count|spin|reader|note|paint|heap|pingd|ping|cinfo|ls|rinfo|plot|board|peek|cube|gallery|today) pid=(\d+) frames=(\d+)")
# The assembly programs (user/hello.ld) lease seven frames; C and Rust
# programs as many as their ELF needs (ADR-0355), all returned at exit.
ASSEMBLY = {"hello", "fault", "count", "spin", "reader", "note", "paint", "heap", "pingd", "ping"}
APP_FILE = re.compile(r"WOLFOS_APP_FILE path=apps/(hello|paint|plot)\.elf bytes=(\d+)")
APP_WINDOW = re.compile(r"WOLFOS_APP_WINDOW pid=(\d+) handle=(0x[0-9a-f]+) width=240 height=160 title=Paint")
APP_FAULT = re.compile(r"WOLFOS_APP_FAULT name=fault pid=(\d+) vector=14 error=0x([0-9a-f]+) rip=0x([0-9a-f]+) cpl=3")


SMP_PREPARED = "WOLFOS_SMP_DESKTOP_PREPARED ok=1 cpus=2 aps=1"
SMP_ONLINE = "WOLFOS_SMP_DESKTOP_AP cpu=1 online=1"
APP_CPU = re.compile(
    r"WOLFOS_APP_CPU name=([a-z]+) pid=(\d+) cpu=([0-3]) ran=0x([0-9a-f]+) slices=(\d+) migrations=(\d+)"
)
APP_MIGRATE = re.compile(r"WOLFOS_APP_MIGRATE pid=(\d+) from=([0-3]) to=([0-3])")
APP_SHOOTDOWN = re.compile(r"WOLFOS_APP_SHOOTDOWN pid=(\d+) targets=0x([0-9a-f]+) acked=0x([0-9a-f]+)")


def check_smp(rows: list[str]) -> str:
    """ADR-0360, ADR-0361: with -smp 2 the desktop prepares its one AP,
    which comes online before the first program starts. Every program is
    placed on that AP and runs there at CPL3; spin, which never yields,
    gets more than one slice there, preempted by the AP's own timer. When
    the AP holds two programs and the BSP none, one moves to the BSP between
    its slices, and back once the AP is free: at least one program moves.
    Each exit is preceded by where its program ran and how it moved, and a
    program that ran on more than one CPU by the retirement TLB round every
    one of them acknowledged before its frames went back."""
    if rows.count(SMP_PREPARED) != 1:
        raise ValueError(f"expected {SMP_PREPARED!r} once")
    online = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_SMP_DESKTOP_AP ")]
    if [rows[i] for i in online] != [SMP_ONLINE]:
        raise ValueError(f"expected AP 1 online once and never offline, got {[rows[i] for i in online]}")
    spawns = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_SPAWN ")]
    if not spawns or online[0] > spawns[0]:
        raise ValueError("AP 1 must come online before the first program starts")
    moves: dict[str, list[tuple[int, int]]] = {}
    for row in rows:
        if row.startswith("WOLFOS_APP_MIGRATE "):
            match = APP_MIGRATE.fullmatch(row)
            if not match or match.group(2) == match.group(3):
                raise ValueError(f"malformed move: {row}")
            moves.setdefault(match.group(1), []).append((int(match.group(2)), int(match.group(3))))
    exits = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_EXIT ")]
    cpus = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_CPU ")]
    shootdowns = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_SHOOTDOWN ")]
    if len(cpus) != len(exits):
        raise ValueError("expected one WOLFOS_APP_CPU line for each exit")
    slices, moved, rounds = {}, 0, 0
    for i, exit_at in zip(cpus, exits):
        match = APP_CPU.fullmatch(rows[i])
        exit_match = APP_EXIT.fullmatch(rows[exit_at])
        if not match or not exit_match or match.groups()[:2] != exit_match.groups()[:2]:
            raise ValueError(f"malformed or mismatched placement: {rows[i]}")
        name, pid, cpu, ran, count, migrations = match.groups()
        ran, migrations = int(ran, 16), int(migrations)
        if ran & 0b10 == 0 or ran & ~0b11 or int(count) < 1:
            raise ValueError(f"{name} did not run on AP 1: {rows[i]}")
        chain = moves.get(pid, [])
        # Placed on AP 1; each move starts where the last one ended.
        path = [1] + [to for _, to in chain]
        if (len(chain) != migrations or any(f != path[k] for k, (f, _) in enumerate(chain))
                or path[-1] != int(cpu) or any(ran >> c & 1 and c not in path for c in range(2))):
            raise ValueError(f"{name}'s moves {chain} do not match {rows[i]}")
        between = [k for k in shootdowns if i < k < exit_at]
        if ran == 0b11:
            want = f"WOLFOS_APP_SHOOTDOWN pid={pid} targets=0x3 acked=0x3"
            if [rows[k] for k in between] != [want] or exit_at != between[0] + 1 or between[0] != i + 1:
                raise ValueError(f"{name} ran on two CPUs: expected {want!r} between its placement and exit")
            rounds += 1
        elif between or exit_at != i + 1:
            raise ValueError(f"{name} ran on one CPU: its exit must follow its placement directly")
        moved += migrations > 0
        slices[name] = max(slices.get(name, 0), int(count))
    if len(shootdowns) != rounds or set(moves) - {APP_CPU.fullmatch(rows[i]).group(2) for i in cpus}:
        raise ValueError("every TLB round and move must belong to a program that exited")
    if moved < 1 or rounds < 1:
        raise ValueError("expected a program to move between the AP and the BSP and run on both")
    if slices.get("spin", 0) < 2:
        raise ValueError("spin never yields: it must get more than one slice on AP 1")
    return (f"all {len(cpus)} programs ran on AP 1, {moved} moved between CPUs, {rounds} ran on both and "
            f"each CPU acknowledged its TLB round, spin in {slices['spin']} preempted slices")


APP_RECALL = re.compile(r"WOLFOS_APP_RECALL pid=(\d+) cpu=([1-3]) why=(kill|grant|move)")
APP_RECALLED = re.compile(r"WOLFOS_APP_RECALLED pid=(\d+) cpu=([1-3])")


def check_recall(rows: list[str]) -> str:
    """ADR-0362: the desktop calls a slice back from its AP with an IPI.
    Every recall line is well formed and every program that took one
    exited; at least one AP took a recall at CPL3; and spin, killed while
    it ran on AP 1, was called back for the kill and took it there before
    its exit, rather than running out its slice."""
    recalls = [APP_RECALL.fullmatch(r) for r in rows if r.startswith("WOLFOS_APP_RECALL ")]
    taken = [APP_RECALLED.fullmatch(r) for r in rows if r.startswith("WOLFOS_APP_RECALLED ")]
    if not all(recalls) or not all(taken):
        raise ValueError("malformed recall line")
    exited = {m.group(2) for m in (APP_EXIT.fullmatch(r) for r in rows) if m}
    if any(m.group(1) not in exited for m in recalls + taken):
        raise ValueError("a recall names a program that never exited")
    if not taken:
        raise ValueError("no AP took a recall IPI")
    spin_cpu = [APP_CPU.fullmatch(r) for r in rows if r.startswith("WOLFOS_APP_CPU name=spin ")]
    if len(spin_cpu) != 1 or not spin_cpu[0]:
        raise ValueError("expected spin's placement once")
    if spin_cpu[0].group(3) == "1":
        exit_at = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_APP_EXIT name=spin "))
        kill = [i for i, r in enumerate(rows[:exit_at]) if r == "WOLFOS_APP_RECALL pid=3 cpu=1 why=kill"]
        took = [i for i, r in enumerate(rows[:exit_at]) if r == "WOLFOS_APP_RECALLED pid=3 cpu=1"]
        if len(kill) != 1 or not any(i > kill[0] for i in took):
            raise ValueError("spin was killed on AP 1 without being called back there first")
    return f"{len(recalls)} recall IPIs sent and {len(taken)} taken at CPL3"


def reader_run(pid: int, size: int) -> tuple[str, int, int, int]:
    """A reader exit: status 0, and its system calls for a `size`-byte
    file: OPEN, a READ per 64 bytes and one at the end, PUTC each byte,
    CLOSE, two OPENs, a READ and EXIT."""
    reads = -(-size // 64) + 1
    return ("reader", pid, 0, 1 + reads + size + 1 + 1 + 1 + 1 + 1)


def check_apps(rows: list[str], readme: int, today: int) -> str:
    """The Ring 3 runs: hello exits 0, fault is stopped by a user page
    fault, count finishes while spin runs, spin is killed after it was
    preempted at least once, hello runs from WolfFS, and reader reads
    docs/readme.txt, then the notes/today.txt it is given as an argument,
    through the file calls, leaving one file for the desktop to close
    each time."""
    if any(row.startswith("WOLFOS_APP_REFUSED") for row in rows):
        raise ValueError("a Ring 3 program was refused")
    spawns = [APP_SPAWN.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_SPAWN ")]
    exits = [APP_EXIT.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_EXIT ")]
    faults = [APP_FAULT.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_FAULT ")]
    files = [APP_FILE.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_FILE ")]
    if (len(files) != 4 or not all(files) or [m.group(1) for m in files] != ["hello", "paint", "paint", "plot"]
            or not all(0 < int(m.group(2)) < 32768 for m in files)):
        raise ValueError(f"expected hello loaded once from apps/hello.elf, paint twice, then plot, got {files}")
    expected_spawns = [("hello", "1"), ("fault", "2"), ("spin", "3"), ("count", "4"), ("hello", "5"),
                       ("reader", "6"), ("reader", "7"), ("note", "8"), ("paint", "9"), ("paint", "10"), ("heap", "11"),
                       ("pingd", "12"), ("ping", "13"), ("cinfo", "14"), ("ls", "15"), ("rinfo", "16"),
                       ("plot", "17"), ("board", "18"), ("peek", "19"), ("cube", "20"), ("gallery", "21")]
    if not all(spawns) or [m.groups()[:2] for m in spawns] != expected_spawns:
        raise ValueError(f"spawns wrong: {[m and m.group(0) for m in spawns]}")
    leased = {m.group(2): int(m.group(3)) for m in spawns}
    if any(leased[m.group(2)] != 7 for m in spawns if m.group(1) in ASSEMBLY) or not all(7 <= n <= 36 for n in leased.values()):
        raise ValueError(f"wrong launch leases: {leased}")
    runs = RUNS + (reader_run(6, readme), reader_run(7, today), NOTE_RUN)
    if len(exits) != len(expected_spawns) or not all(exits) or len(faults) != 1 or not faults[0]:
        raise ValueError(f"expected {len(expected_spawns)} well-formed exits and one fault, got {exits} {faults}")
    for match in exits:
        if int(match.group(6)) != leased[match.group(2)]:
            raise ValueError(f"{match.group(1)} did not give back every frame it leased: {match.group(0)}")
    for match, (name, pid, code, calls) in zip(exits, runs):
        if match.groups()[:4] != (name, str(pid), str(code), str(calls)):
            raise ValueError(f"{name} run wrong: {match.group(0)}")
    by_pid = {m.group(2): m for m in exits}
    windows = check_paint(rows, [by_pid["9"], by_pid["10"]])
    name, pid, code, calls = HEAP_RUN
    if by_pid["11"].groups()[:4] != (name, str(pid), str(code), str(calls)):
        raise ValueError(f"heap run wrong: {by_pid['11'].group(0)}")
    for pid, name, least in (("14", "cinfo", CINFO_CALLS), ("15", "ls", LS_CALLS), ("16", "rinfo", RINFO_CALLS),
                             ("17", "plot", PLOT_CALLS), ("12", "pingd", PINGD_CALLS), ("13", "ping", PING_CALLS),
                             ("18", "board", BOARD_CALLS), ("19", "peek", PEEK_CALLS), ("20", "cube", CUBE_CALLS),
                             ("21", "gallery", GALLERY_CALLS)):
        match = by_pid[pid]
        if match.groups()[:3] != (name, pid, "0") or int(match.group(4)) < least:
            raise ValueError(f"{name} run wrong: {match.group(0)}")
    plot_windows = [row for row in rows if row.startswith(PLOT_WINDOW)]
    if (len(plot_windows) != 1
            or not re.fullmatch(r"WOLFOS_APP_WINDOW pid=17 handle=0x[0-9a-f]+ width=320 height=200 title=Plot",
                                plot_windows[0])):
        raise ValueError(f"expected one 320x200 Plot window from pid 17, got {plot_windows}")
    cube_windows = [row for row in rows if row.startswith(CUBE_WINDOW)]
    if (len(cube_windows) != 1
            or not re.fullmatch(r"WOLFOS_APP_WINDOW pid=20 handle=0x[0-9a-f]+ width=240 height=208 title=Cube",
                                cube_windows[0])):
        raise ValueError(f"expected one 240x208 Cube window from pid 20, got {cube_windows}")
    gallery_windows = [row for row in rows if row.startswith(GALLERY_WINDOW)]
    if (len(gallery_windows) != 1
            or not re.fullmatch(r"WOLFOS_APP_WINDOW pid=21 handle=0x[0-9a-f]+ width=240 height=160 title=Gallery",
                                gallery_windows[0])):
        raise ValueError(f"expected one 240x160 Gallery window from pid 21, got {gallery_windows}")
    if leased["17"] <= 7:
        raise ValueError(f"plot's segments span pages: it must lease more than 7 frames, got {leased['17']}")
    closed = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_PORTS_CLOSED ")]
    ping_exit = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_EXIT name=ping ")]
    if [rows[i] for i in closed] != [PORTS_CLOSED] or closed[0] > ping_exit[0]:
        raise ValueError(f"expected ping's one port closed for it, before its exit, got {[rows[i] for i in closed]}")
    # Heap frames go back before the exit they belong to: heap's 24675, the
    # stack every C and Rust program maps (16 pages, a table and its
    # record) and any pages their runtimes mapped.
    exit_at = {m.group(2): i for i, m in ((i, APP_EXIT.fullmatch(row)) for i, row in enumerate(rows)) if m}
    freed = {}
    for i, row in enumerate(rows):
        if row.startswith("WOLFOS_APP_HEAP_FREED "):
            match = re.fullmatch(r"WOLFOS_APP_HEAP_FREED pid=(\d+) frames=(\d+)", row)
            if not match or match.group(1) in freed or i > exit_at.get(match.group(1), -1) or int(match.group(2)) < 1:
                raise ValueError(f"heap frames freed out of place: {row}")
            freed[match.group(1)] = int(match.group(2))
    if freed.get("11") != 24675 or freed.get("18") != 18 or freed.get("19") != 18:
        raise ValueError(f"expected heap's 24675 frames and board's and peek's stacks freed, got {freed}")
    if set(freed) != {"11", *C_AND_RUST} or min(freed.values()) < 18:
        raise ValueError(f"expected frames back from heap and every C and Rust program, got {freed}")
    shared = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_SHARED_FREED ")]
    if [rows[i] for i in shared] != [SHARED_FREED] or shared[0] > exit_at["18"] or shared[0] < exit_at["19"]:
        raise ValueError(f"expected board's shared page freed at its end, after peek's, got {[rows[i] for i in shared]}")
    if int(exits[3].group(5)) < 1:
        raise ValueError("spin was never preempted by the clock")
    pid, error, rip = faults[0].groups()
    # A user-mode read (U=1, W=0) of a supervisor or missing page, at a
    # user address: never a kernel fault.
    code = int(error, 16)
    if pid != "2" or code & 0x4 == 0 or code & 0x2 or int(rip, 16) >= 1 << 47:
        raise ValueError(f"fault was not a CPL3 read fault: {faults[0].group(0)}")
    closed = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_FILES_CLOSED ")]
    reader_exit = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_EXIT name=reader ")]
    want = ["WOLFOS_APP_FILES_CLOSED pid=6 files=1", "WOLFOS_APP_FILES_CLOSED pid=7 files=1"]
    if [rows[i] for i in closed] != want or any(c > e for c, e in zip(closed, reader_exit)):
        raise ValueError(f"expected each reader's one open file closed for it, got {[rows[i] for i in closed]}")
    if [row for row in rows if row.startswith("WOLFOS_APP_PRIORITY ")] != ["WOLFOS_APP_PRIORITY pid=3 priority=high"]:
        raise ValueError("expected nice to raise spin's priority once")
    saves = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_SAVED ")]
    note_exit = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_EXIT name=note ")]
    if [rows[i] for i in saves] != [NOTE_SAVED] or saves[0] > note_exit[0]:
        raise ValueError(f"expected note to save data/note/note.txt once, got {[rows[i] for i in saves]}")
    order = [i for i, row in enumerate(rows) if row.startswith(("WOLFOS_APP_FAULT", "WOLFOS_APP_EXIT name=fault"))]
    if not rows[order[0]].startswith("WOLFOS_APP_FAULT"):
        raise ValueError("the fault line must come before fault's exit")
    return (f"hello exited 0, fault stopped by #PF, count finished while spin ran, "
            f"spin killed after {exits[3].group(5)} ticks, hello ran again from WolfFS, "
            f"reader read docs/readme.txt and its argument notes/today.txt through file calls, "
            f"note saved data/note/note.txt in its own folder, {windows}, "
            f"heap mapped, protected and unmapped pages and its last 24675 frames went back, "
            f"ping found pingd's port by name and got its pong, cinfo and ls ran in C, rinfo in Rust, "
            f"plot ran from WolfFS with {leased['17']} frames, every leased frame freed, "
            f"peek (Rust) read board's (C) shared page read-only, was refused write access, and the page went back, "
            f"cube (Rust) drew in 3D, gallery (Rust) drew one WolfGPU image three times")


def check_paint(rows: list[str], exits: list[re.Match]) -> str:
    """paint (ADR-0349): its first run opens one window, closes it itself
    and exits 0 after at least its known calls; its second is killed and
    the desktop closes the window it left, before its exit is reported."""
    first, second = exits
    if first.groups()[:3] != ("paint", "9", "0") or int(first.group(4)) < PAINT_CALLS:
        raise ValueError(f"paint's first run wrong: {first.group(0)}")
    if second.groups()[:3] != ("paint", "10", "-9") or int(second.group(4)) < 1:
        raise ValueError(f"paint's second run wrong: {second.group(0)}")
    opened = [APP_WINDOW.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_WINDOW ") and row.endswith("title=Paint")]
    if not all(opened) or [m.group(1) for m in opened] != ["9", "10"]:
        raise ValueError(f"expected one 240x160 Paint window for each run, got {opened}")
    if opened[0].group(2) == opened[1].group(2):
        raise ValueError("a new window must get a new handle")
    closed = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_WINDOWS_CLOSED ")]
    killed = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_APP_EXIT name=paint pid=10 ")]
    if [rows[i] for i in closed] != ["WOLFOS_APP_WINDOWS_CLOSED pid=10 windows=1"] or closed[0] > killed[0]:
        raise ValueError(f"expected the killed paint's one window closed for it, got {[rows[i] for i in closed]}")
    return "paint opened its own window from WolfFS, drew in it and closed it, and a killed paint's window was reclaimed"


def check_paint_screen(image: bytes, r: "Ready") -> str:
    """paint's window on top: its title strip and one whole blue box."""
    width, height, pixels = ppm(image)
    if width < r.x0 + r.width or height < r.y0 + r.height:
        raise ValueError("screendump smaller than the desktop")
    colours = [tuple(pixels[i:i + 3]) for i in range(0, len(pixels), 3)]
    blue, strip = colours.count(PAINT_BLUE), colours.count(PAINT_STRIP)
    # A 12x12 box; the arrow may cover a few of its pixels.
    if not 100 <= blue <= 144 or strip < 240 * 10:
        raise ValueError(f"paint's window not shown: {blue} box pixels, {strip} strip pixels")
    return f"screendump: paint's window shows its scene and its box ({blue} box pixels)"


# What the smoke types into WolfEditor before saving notes/today.txt.
EDITED = ("w", "o", "l", "f", "spc")


def check_files_line(rows: list[str], ready_at: int) -> tuple[int, int, int]:
    """The one WolfFS volume line, before READY: generation, files, free KiB."""
    lines = [(i, row) for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_FILES ")]
    if len(lines) != 1:
        raise ValueError(f"expected one WOLFOS_DESKTOP_FILES line, got {len(lines)}")
    at, row = lines[0]
    match = FILES_LINE.match(row)
    if not match or at > ready_at:
        raise ValueError(f"bad or late WolfFS volume line: {row}")
    generation, files, free = (int(v) for v in match.groups())
    if generation < 2 or files != 4 or not 4000 < free < 4096:
        raise ValueError(f"unexpected WolfFS volume: {row}")
    return generation, files, free


def start_point(r: "Ready") -> tuple[int, int]:
    """A point inside the taskbar's Wolf button, in desktop coordinates."""
    return r.width - TASKBAR_BUTTON[0] - START_W + 10, r.height - TASKBAR_H // 2


def launcher_corner(r: "Ready") -> tuple[int, int]:
    """The launcher menu's top-left corner, in desktop coordinates."""
    right = r.width - TASKBAR_BUTTON[0] - LAUNCHER_MARGIN
    return right - LAUNCHER_SIZE[0], r.height - TASKBAR_H - LAUNCHER_MARGIN - LAUNCHER_SIZE[1]


def maximized_grid(r: "Ready") -> tuple[int, int]:
    """The grid a maximised terminal takes on this desktop."""
    work = r.height - BELOW_STATUS - TASKBAR_H
    cols = min(MAX_GRID[0], (r.width - 2 * FRAME_OFFSET[0]) // CELL[0])
    rows = min(MAX_GRID[1], (work - FRAME_OFFSET[1] - GRIP) // CELL[1])
    return cols, rows


def taskbar_point(r: "Ready", index: int) -> tuple[int, int]:
    """A point inside taskbar button `index`, in desktop coordinates."""
    return TASKBAR_BUTTON[0] + index * TASKBAR_BUTTON[1] + 20, r.height - TASKBAR_H // 2


def taskbar_colour(source: str) -> tuple[int, int, int]:
    """The taskbar's own colour, read from the Rust source."""
    found = re.findall(r"^pub const BAR: u32 = 0x([0-9a-f_]+);", source, re.MULTILINE)
    if len(found) != 1:
        raise ValueError("taskbar colour not published exactly once")
    value = int(found[0].replace("_", ""), 16)
    return (value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF


def focused_button_colour(source: str) -> tuple[int, int, int]:
    """The focused taskbar button's colour, read from the Rust source."""
    found = re.findall(r"State::Focused => Colours \{ button: 0x([0-9a-f_]+),", source)
    if len(found) != 1:
        raise ValueError("focused taskbar colour not published exactly once")
    value = int(found[0].replace("_", ""), 16)
    return (value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF


def check_settings(image: bytes, r: "Ready", colours: dict, focused: tuple[int, int, int]) -> str:
    """WolfSettings open and active, its taskbar button focused."""
    width, height, pixels = ppm(image)

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * width + x) * 3
        return tuple(pixels[i:i + 3])

    fx, fy = r.x0 + r.sx - FRAME_OFFSET[0], r.y0 + r.sy - FRAME_OFFSET[1]
    if at(fx + 2, fy + 2) != colours["ACTIVE"]:
        raise ValueError(f"WolfSettings' title bar is {at(fx + 2, fy + 2)}, not active")
    bx, by = taskbar_point(r, 2)
    # Right of the label.
    if at(r.x0 + bx + 88, r.y0 + by) != focused:
        raise ValueError(f"WolfSettings' taskbar button is {at(r.x0 + bx + 88, r.y0 + by)}, not focused")
    return "screendump: WolfSettings launched from the taskbar, active, its button focused"


def frame_colours(source: str) -> dict[str, tuple[int, int, int]]:
    """The active and inactive title bar colours, read from the Rust source."""
    colours = {}
    for name in ("ACTIVE", "INACTIVE"):
        found = re.findall(rf"const {name}: Colours = Colours {{ edge: 0x[0-9a-f_]+, title: 0x([0-9a-f_]+),", source)
        if len(found) != 1:
            raise ValueError(f"{name} frame colours not published exactly once")
        value = int(found[0].replace("_", ""), 16)
        colours[name] = ((value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF)
    return colours


class Ready:
    def __init__(self, match: re.Match):
        values = [int(v) for v in match.groups()]
        (self.width, self.height, self.x0, self.y0, self.tx, self.ty, self.mx, self.my,
         self.sx, self.sy) = values

    @property
    def centre(self) -> tuple[int, int]:
        return self.width // 2, self.height // 2


def ready(output: str) -> Ready:
    rows = [r for r in output.splitlines() if r.startswith("WOLFOS_DESKTOP_READY")]
    if len(rows) != 1:
        raise ValueError(f"expected one READY line, got {len(rows)}")
    match = READY.fullmatch(rows[0].rstrip("\r"))
    if not match:
        raise ValueError(f"READY line malformed: {rows[0]!r}")
    return Ready(match)


def plan(r: Ready) -> list[tuple[str, int, int]]:
    """Pointer targets: the status bar, the terminal, then the drag."""
    cx, cy = r.centre
    if not (r.ty + 20 <= cy < r.ty + 380):
        raise ValueError("the pointer does not start on the terminal")
    return [("status", 0, STATUS_Y - cy), ("terminal", 0, cy - STATUS_Y)]


PCI_LINE = re.compile(r"WOLFOS_PCI_OK devices=[0-9]+ displays=[0-9]+ networks=([0-9]+) storage=[0-9]+")
OFFLINE_LINE = re.compile(r"WOLFOS_NETWORK_OFFLINE adapters=([0-9]+) drivers=0")


def check_offline(rows: list[str], adapters: str) -> None:
    """The desktop boots with no network driver (ADR-0391): one offline line
    before WOLFOS_BOOT_OK naming the adapters PCI found. `adapters` is
    "none" when QEMU had no network adapter, "some" when it had its default."""
    pci = [PCI_LINE.fullmatch(row) for row in rows if row.startswith("WOLFOS_PCI_OK ")]
    offline = [(i, OFFLINE_LINE.fullmatch(row)) for i, row in enumerate(rows)
               if row.startswith("WOLFOS_NETWORK_OFFLINE ")]
    if len(pci) != 1 or pci[0] is None or len(offline) != 1 or offline[0][1] is None:
        raise ValueError("expected one PCI summary and one WOLFOS_NETWORK_OFFLINE line")
    at, line = offline[0]
    if at > rows.index("WOLFOS_BOOT_OK") or line.group(1) != pci[0].group(1):
        raise ValueError("the offline line must come before boot and match PCI's network count")
    if (int(line.group(1)) == 0) != (adapters == "none"):
        raise ValueError(f"{line.group(1)} network adapters, expected {adapters}")


def check_session_viewport(rows: list[str], at: int, r: Ready) -> str:
    """The full desktop session fills its screen unscaled. Scaled modes have
    a viewport test of their own."""
    found = [(i, VIEWPORT.fullmatch(row)) for i, row in enumerate(rows)
             if row.startswith("WOLFOS_DESKTOP_VIEWPORT")]
    if len(found) != 1 or found[0][0] != at + 1 or found[0][1] is None:
        raise ValueError("expected exactly one valid viewport immediately after READY")
    lw, lh, fw, fh, x, y, pw, ph, pitch = map(int, found[0][1].groups())
    if ((lw, lh, x, y) != (r.width, r.height, r.x0, r.y0)
            or (pw, ph) != (lw, lh) or min(lw, lh) <= 0
            or (fw, fh) != (pw, ph) or (x, y) != (0, 0)
            or pitch < fw*4 or pitch % 4):
        raise ValueError("desktop session viewport is not the whole screen, unscaled")
    return rows[at+1]


def validate(output: str, events: list[dict], returncode: int, adapters: str = "some") -> str:
    """Check the serial log and the QMP events of one run."""
    for flag in FORBIDDEN:
        if flag in output:
            raise ValueError(f"unexpected {flag}")
    rows = [row.rstrip("\r") for row in output.splitlines()]
    if rows.count("WOLFOS_BOOT_OK") != 1:
        raise ValueError("expected one WOLFOS_BOOT_OK")
    check_offline(rows, adapters)
    r = ready(output)
    boot = rows.index("WOLFOS_BOOT_OK")
    at = next(i for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_READY"))
    if not boot < at:
        raise ValueError("desktop shown before WOLFOS_BOOT_OK")
    check_files_line(rows, at)
    readme = seeded_size(WOLF_FILES_SOURCE.read_text(), "docs/readme.txt")
    today = seeded_size(WOLF_FILES_SOURCE.read_text(), "notes/today.txt")
    viewport = check_session_viewport(rows, at, r)
    marks = [row for row in rows[at + 1:] if row.startswith("WOLFOS_DESKTOP_")]
    expected = [
        viewport,
        "WOLFOS_DESKTOP_COMMAND name=mem",
        # What is free (ADR-0547), whose numbers are looked at below.
        "WOLFOS_DESKTOP_MEMORY",
        "WOLFOS_DESKTOP_COMMAND name=cpu",
        "WOLFOS_DESKTOP_COMMAND name=help",
        "WOLFOS_DESKTOP_COMMAND name=help",
        "WOLFOS_DESKTOP_COMMAND name=pci",
        "WOLFOS_DESKTOP_COMMAND name=devices",
        "WOLFOS_DESKTOP_COMMAND name=clear",
        "WOLFOS_DESKTOP_COMMAND name=font",
        "WOLFOS_DESKTOP_FOCUS window=1",
        "WOLFOS_DESKTOP_FOCUS window=2",
        f"WOLFOS_DESKTOP_MOVED window=2 x={r.tx + DRAG[0]} y={r.ty + DRAG[1]}",
        "WOLFOS_DESKTOP_FOCUS window=3",
        f"WOLFOS_DESKTOP_MOVED window=3 x={r.mx + MONITOR_DRAG[0]} y={r.my + MONITOR_DRAG[1]}",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_FOCUS window=4",
        "WOLFOS_DESKTOP_WINDOW app=4 state=open",
        "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1",
        "WOLFOS_DESKTOP_LAYOUT name=us",
        "WOLFOS_DESKTOP_SETTINGS_SAVED file=settings.conf layout=us speed=1",
        "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1",
        "WOLFOS_DESKTOP_POINTER_SPEED value=2",
        "WOLFOS_DESKTOP_SETTINGS_SAVED file=settings.conf layout=us speed=2",
        "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1",
        "WOLFOS_DESKTOP_POINTER_SPEED value=1",
        "WOLFOS_DESKTOP_SETTINGS_SAVED file=settings.conf layout=us speed=1",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=4 state=closed",
        "WOLFOS_DESKTOP_FOCUS window=3",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=3 state=minimized",
        "WOLFOS_DESKTOP_FOCUS window=3",
        "WOLFOS_DESKTOP_WINDOW app=3 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_RESIZE window=2 cols={} rows={} maximized=1".format(*maximized_grid(r)),
        f"WOLFOS_DESKTOP_MOVED window=2 x={FRAME_OFFSET[0]} y={BELOW_STATUS + FRAME_OFFSET[1]}",
        "WOLFOS_DESKTOP_RESIZE window=2 cols={} rows={} maximized=0".format(*TERMINAL_GRID),
        f"WOLFOS_DESKTOP_MOVED window=2 x={r.tx + DRAG[0]} y={r.ty + DRAG[1]}",
        "WOLFOS_DESKTOP_RESIZE window=2 cols={} rows={} maximized=0".format(*GRIP_GRID),
        "WOLFOS_DESKTOP_FOCUS window=6",
        "WOLFOS_DESKTOP_LAUNCHER state=open",
        "WOLFOS_DESKTOP_FOCUS window=4",
        "WOLFOS_DESKTOP_LAUNCHER state=closed",
        "WOLFOS_DESKTOP_WINDOW app=4 state=open",
        "WOLFOS_DESKTOP_FOCUS window=6",
        "WOLFOS_DESKTOP_LAUNCHER state=open",
        "WOLFOS_DESKTOP_FOCUS window=4",
        "WOLFOS_DESKTOP_LAUNCHER state=closed",
        "WOLFOS_DESKTOP_FOCUS window=7",
        "WOLFOS_DESKTOP_WINDOW app=7 state=open",
        f"WOLFOS_DESKTOP_FILE_OPENED path=docs/readme.txt bytes={readme} crc=ok",
        # hello.txt into the trash, with the list that says where it was; the
        # trash emptied.
        "WOLFOS_DESKTOP_FILES_CHANGED files=6 generation_advanced=1",
        "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_FOCUS window=8",
        "WOLFOS_DESKTOP_WINDOW app=8 state=open",
        f"WOLFOS_DESKTOP_EDITOR_SAVED path=notes/today.txt bytes={today + len(EDITED)}",
        "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_FOCUS window=7",
        "WOLFOS_DESKTOP_WINDOW app=8 state=closed",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_COMMAND name=mkdir",
        "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=cp",
        "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=ps",
        "WOLFOS_DESKTOP_COMMAND name=nice",
        "WOLFOS_DESKTOP_COMMAND name=kill",
        "WOLFOS_DESKTOP_COMMAND name=install",
        "WOLFOS_DESKTOP_FILES_CHANGED files=6 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        # note's save, seen at the next key: one more file.
        "WOLFOS_DESKTOP_FILES_CHANGED files=7 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=install",
        "WOLFOS_DESKTOP_FILES_CHANGED files=8 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=run",
        # paint's window, seen at B; closed by Q, seen at the next key.
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_DESKTOP_COMMAND name=run",
        # The second window, seen at Alt; Tab goes back to the terminal.
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_COMMAND name=kill",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        # ls and rinfo; plot installed and run from WolfFS, its window
        # seen at Q and closed by it, seen at the next key.
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=install",
        "WOLFOS_DESKTOP_FILES_CHANGED files=9 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        # board in the background, then peek.
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_COMMAND name=run",
        # cube's window, seen at the screendump's wait; closed by Q.
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        # gallery's window, the same way.
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_DESKTOP_COMMAND name=poweroff",
    ]
    apps = check_apps(rows, readme, today + len(EDITED))
    smp = check_smp(rows)
    recall = check_recall(rows)
    inputs = [m for m in marks if m.startswith("WOLFOS_DESKTOP_INPUT ")]
    others = [m for m in marks if not m.startswith("WOLFOS_DESKTOP_INPUT ")]
    free = [MEMORY.fullmatch(m) for m in others if m.startswith("WOLFOS_DESKTOP_MEMORY")]
    others = ["WOLFOS_DESKTOP_MEMORY" if MEMORY.fullmatch(m) else m for m in others]
    if others != expected:
        raise ValueError(f"desktop events {others} != {expected}")
    # The volume is the RAM disk's 4 MiB, less what WolfFS and its files take.
    if not (0 < int(free[0][1]) and 0 < int(free[0][2]) < 4096):
        raise ValueError(f"free memory malformed: {free[0][0]!r}")
    if len(inputs) != 1 or marks[-1] != inputs[0]:
        raise ValueError("expected one input count line, last")
    match = INPUT.fullmatch(inputs[0])
    if not match:
        raise ValueError(f"input counts malformed: {inputs[0]!r}")
    kirq, keoi, kdrop, klost, mirq, meoi, mdrop, mlost, resync, overflow = (int(v) for v in match.groups())
    # The 45 keys (including Left GUI) each have a make and a break.
    # Extended PS/2 keys may cost additional bytes, so 90 is a lower bound.
    if kirq != keoi or kirq < 90 or kdrop or klost:
        raise ValueError(f"keyboard counts {kirq}/{keoi} dropped={kdrop} lost={klost}")
    # At least two clicks and three moves, three bytes a packet.
    if mirq != meoi or mirq < 3 * 7 or mdrop or mlost or resync or overflow:
        raise ValueError(f"mouse counts {mirq}/{meoi} dropped={mdrop} lost={mlost} resync={resync} overflow={overflow}")
    if not any(row.startswith("WOLFOS_ACPI_POWEROFF ") for row in rows):
        raise ValueError("no PM1 write for poweroff")
    shutdowns = [e for e in events if e.get("event") == "SHUTDOWN"]
    if len(shutdowns) != 1:
        raise ValueError(f"expected one QMP SHUTDOWN, got {len(shutdowns)}")
    data = shutdowns[0].get("data", {})
    if data.get("guest") is not True or data.get("reason") != "guest-shutdown":
        raise ValueError(f"VM stopped for another reason: {data}")
    if any(e.get("event") in ("RESET", "GUEST_PANICKED") for e in events):
        raise ValueError("VM reset or panicked")
    if returncode != 0:
        raise ValueError(f"QEMU exited with {returncode}")
    return (f"desktop {r.width}x{r.height}: mem/editing/completion/history/font ran, focus moved by clicks, terminal dragged to "
            f"{r.tx + DRAG[0]},{r.ty + DRAG[1]}, {apps}, {smp}, {recall}, poweroff after {kirq} keyboard and {mirq} mouse IRQs")


def ppm(data: bytes) -> tuple[int, int, bytes]:
    """Parse a binary P6 image with maxval 255."""
    fields: list[bytes] = []
    i = 0
    while len(fields) < 4:
        while data[i:i + 1].isspace():
            i += 1
        if data[i:i + 1] == b"#":
            i = data.index(b"\n", i) + 1
            continue
        j = i
        while not data[j:j + 1].isspace():
            j += 1
        fields.append(data[i:j])
        i = j
    if fields[0] != b"P6" or fields[3] != b"255":
        raise ValueError("not a P6 image with maxval 255")
    width, height = int(fields[1]), int(fields[2])
    pixels = data[i + 1:]
    if len(pixels) != width * height * 3:
        raise ValueError("image size does not match its header")
    return width, height, pixels


def monitor_title(r: Ready) -> tuple[int, int]:
    """A point on WolfMonitor's title bar, right of the dragged terminal."""
    fx, fy = r.mx - FRAME_OFFSET[0], r.my - FRAME_OFFSET[1]
    x, y = fx + 150, fy + 8
    terminal_right = r.tx + DRAG[0] + 600
    if x <= terminal_right or not (0 <= y < r.height):
        raise ValueError("WolfMonitor's title bar is not clear of the terminal")
    return x, y


def check_frames(image: bytes, r: Ready, colours: dict[str, tuple[int, int, int]]) -> str:
    """WolfMonitor's frame moved and drawn active; the terminal's inactive."""
    width, height, pixels = ppm(image)

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * width + x) * 3
        return tuple(pixels[i:i + 3])

    mfx = r.x0 + r.mx + MONITOR_DRAG[0] - FRAME_OFFSET[0]
    mfy = r.y0 + r.my + MONITOR_DRAG[1] - FRAME_OFFSET[1]
    tfx = r.x0 + r.tx + DRAG[0] - FRAME_OFFSET[0]
    tfy = r.y0 + r.ty + DRAG[1] - FRAME_OFFSET[1]
    if at(mfx + 2, mfy + 2) != colours["ACTIVE"]:
        raise ValueError(f"WolfMonitor's title bar is {at(mfx + 2, mfy + 2)}, not active")
    if at(tfx + 2, tfy + 2) != colours["INACTIVE"]:
        raise ValueError(f"WolfTerminal's title bar is {at(tfx + 2, tfy + 2)}, not inactive")
    # Where WolfMonitor's title bar was is background now.
    old = (r.x0 + r.mx + 40, r.y0 + r.my - FRAME_OFFSET[1] + 2)
    if at(*old) != BACKGROUND:
        raise ValueError(f"WolfMonitor's old title bar still shows {at(*old)}")
    return "screendump: WolfMonitor moved by its title bar and focused, WolfTerminal's frame inactive"


def check_maximized(image: bytes, r: Ready, colours: dict, bar: tuple[int, int, int]) -> str:
    """WolfTerminal maximised: its active frame at the work area's corner,
    its content out to the far corner, the taskbar still below it."""
    width, height, pixels = ppm(image)

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * width + x) * 3
        return tuple(pixels[i:i + 3])

    cols, rows = maximized_grid(r)
    if at(r.x0 + 2, r.y0 + BELOW_STATUS + 2) != colours["ACTIVE"]:
        raise ValueError(f"no active title bar at the work area's corner: {at(r.x0 + 2, r.y0 + BELOW_STATUS + 2)}")
    cx = r.x0 + FRAME_OFFSET[0] + cols * CELL[0] - 1
    cy = r.y0 + BELOW_STATUS + FRAME_OFFSET[1] + rows * CELL[1] - 1
    if at(cx, cy) != TERMINAL_BG:
        raise ValueError(f"the maximised terminal does not reach {cx},{cy}: {at(cx, cy)}")
    if at(cx, cy + GRIP + 1) == TERMINAL_BG:
        raise ValueError("the terminal reaches past its grip strip")
    if at(r.x0, r.y0 + r.height - 1) != bar:
        raise ValueError("the taskbar is not on top of the maximised terminal")
    return f"screendump: WolfTerminal maximised to {cols}x{rows}, the taskbar still on top"


def check_launcher(image: bytes, r: Ready, lit: tuple[int, int, int]) -> str:
    """The launcher open above the Wolf button, its first entry selected,
    the button lit."""
    width, height, pixels = ppm(image)

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * width + x) * 3
        return tuple(pixels[i:i + 3])

    lx, ly = launcher_corner(r)
    # Row 1 (the first entry, selected) is inverse: its far right cell is
    # the selection's background; the heading row's is not.
    sx, sy = r.x0 + lx + LAUNCHER_SIZE[0] - 3, r.y0 + ly + 10 + 5
    if at(sx, sy) != SELECTED:
        raise ValueError(f"no selected launcher entry at {sx},{sy}: {at(sx, sy)}")
    if at(sx, sy - 10) == SELECTED:
        raise ValueError("the launcher's heading is drawn selected")
    if at(sx, sy + 10) == SELECTED:
        raise ValueError("more than one launcher entry is selected")
    bx = r.x0 + r.width - TASKBAR_BUTTON[0] - START_W + 2
    by = r.y0 + r.height - TASKBAR_H // 2
    if at(bx, by) != lit:
        raise ValueError(f"the Wolf button is {at(bx, by)}, not lit")
    return "screendump: the launcher open above the lit Wolf button, its first entry selected"


def check_screen(image: bytes, r: Ready, bar: tuple[int, int, int]) -> str:
    """The arrow at the pointer, the background where the terminal was,
    the taskbar along the desktop's bottom edge."""
    width, height, pixels = ppm(image)
    if (r.x0, r.y0) != (0, 0) or (width, height) != (r.width, r.height):
        raise ValueError("the screendump size is not the desktop's")

    def at(x: int, y: int) -> tuple[int, int, int]:
        i = (y * width + x) * 3
        return tuple(pixels[i:i + 3])

    cx, cy = r.centre
    px, py = cx + DRAG[0], cy + DRAG[1]
    tip = at(r.x0 + px, r.y0 + py)
    fill = at(r.x0 + px + 1, r.y0 + py + 2)
    if tip != ARROW_OUTLINE or fill != ARROW_FILL:
        raise ValueError(f"no arrow at the pointer: tip={tip} fill={fill}")
    # The terminal's old bottom-right corner is uncovered by the drag.
    old = at(r.x0 + r.tx + 599, r.y0 + r.ty + 399)
    if old != BACKGROUND:
        raise ValueError(f"old terminal corner shows {old}")
    # The taskbar covers the bottom edge (ADR-0332); the background starts
    # right above it.
    if at(r.x0, r.y0 + r.height - 1) != bar:
        raise ValueError(f"no taskbar at the desktop's bottom-left corner: {at(r.x0, r.y0 + r.height - 1)}")
    if at(r.x0, r.y0 + r.height - 1 - TASKBAR_H) != BACKGROUND:
        raise ValueError("desktop corner above the taskbar is not the background")
    # After clear, the prompt and font command are on row zero. The next
    # row begins with ΩЖяπ€; verify all six-by-ten pixels of each glyph,
    # independently of the guest's report and away from the mouse cursor.
    patterns = (
        (14, 17, 17, 17, 10, 10, 27, 0, 0, 0),
        (21, 21, 14, 4, 14, 21, 21, 0, 0, 0),
        (0, 0, 0, 15, 17, 15, 9, 0, 0, 0),
        (0, 0, 0, 31, 10, 10, 10, 0, 0, 0),
        (7, 8, 30, 8, 30, 8, 7, 0, 0, 0),
    )
    x0 = r.x0 + r.tx + DRAG[0]
    y0 = r.y0 + r.ty + DRAG[1] + 10
    if not (0 <= x0 <= width - 30 and 0 <= y0 <= height - 10):
        raise ValueError("Unicode sample outside the framebuffer")
    for col, rows in enumerate(patterns):
        for y, bits in enumerate(rows):
            for x in range(6):
                expected = (0xAA, 0xAA, 0xAA) if x < 5 and bits & (0x10 >> x) else (0, 0, 0)
                if at(x0 + col * 6 + x, y0 + y) != expected:
                    raise ValueError(f"Unicode sample pixel mismatch: cell={col} x={x} y={y}")
    return f"screendump {width}x{height}: arrow at {px},{py}, old terminal corner cleared, Unicode sample verified"


class Qmp:
    def __init__(self, path: Path | socket.socket, deadline: float):
        if isinstance(path, socket.socket):
            self.sock = path
        else:
            while True:
                self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    self.sock.connect(str(path))
                    break
                except (FileNotFoundError, ConnectionRefusedError):
                    self.sock.close()
                    if time.monotonic() > deadline:
                        raise TimeoutError("QMP socket never appeared")
                    time.sleep(0.05)
        self.sock.settimeout(10)
        self.stream = self.sock.makefile("rwb")
        self.events: list[dict] = []
        json.loads(self.stream.readline())
        self.execute("qmp_capabilities")

    def execute(self, command: str, **arguments) -> object:
        message = {"execute": command}
        if arguments:
            message["arguments"] = arguments
        self.stream.write(json.dumps(message).encode() + b"\n")
        self.stream.flush()
        while True:
            line = self.stream.readline()
            if not line:
                raise RuntimeError(f"QMP closed during {command}")
            reply = json.loads(line)
            if "event" in reply:
                self.events.append(reply)
            elif "error" in reply:
                raise RuntimeError(f"QMP {command}: {reply['error']}")
            elif "return" in reply:
                return reply["return"]

    def drain(self) -> None:
        """Collect events until QEMU closes the socket."""
        self.sock.settimeout(15)
        try:
            while line := self.stream.readline():
                reply = json.loads(line)
                if "event" in reply:
                    self.events.append(reply)
        except (OSError, ValueError):
            pass

    def keys(self, *names: str) -> None:
        for name in names:
            # "shift-7" is one chord: the modifier held with the key.
            parts = name.split("-") if name.startswith(("shift-", "ctrl-", "alt-", "meta_l-")) else [name]
            self.execute("send-key", keys=[{"type": "qcode", "data": part} for part in parts])

    def send(self, *events: dict) -> None:
        motion = [abs(event["data"]["value"]) for event in events if event["type"] == "rel"]
        if motion and max(motion) > MOST_MOTION:
            for step in strides(events, MOST_MOTION):
                self.send(*step)
            return
        self.execute("input-send-event", events=list(events))
        if any(event["type"] in ("rel", "btn") for event in events):
            # QEMU's PS/2 mouse holds five packets. A motion that does not
            # fit is merged with the next event and takes that event's
            # buttons, so a drag sent faster than the guest reads loses
            # its end. A hand is slower than this.
            time.sleep(0.05)


def key(name: str, down: bool) -> dict:
    return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}


def button(down: bool) -> dict:
    return {"type": "btn", "data": {"down": down, "button": "left"}}


# A PS/2 packet moves at most 127, and QEMU's mouse holds five packets.
MOST_MOTION = 500


def strides(events: tuple[dict, ...], most: int) -> list[list[dict]]:
    """A long motion as several, none longer than `most` along an axis."""
    count = max(-(-abs(event["data"]["value"]) // most) for event in events)
    steps = []
    for n in range(count):
        parts = ((event["data"], event["data"]["value"]) for event in events)
        # Whole numbers that add up to the motion, whatever its sign.
        steps.append([{"type": "rel", "data": {**data, "value": value * (n + 1) // count - value * n // count}}
                      for data, value in parts])
    return steps


def rel(dx: int, dy: int) -> list[dict]:
    return [{"type": "rel", "data": {"axis": "x", "value": dx}},
            {"type": "rel", "data": {"axis": "y", "value": dy}}]


def wait_for(proc: subprocess.Popen, output: bytearray, marker: bytes, deadline: float, start: int = 0) -> None:
    while output.find(marker, start) < 0:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"missing {marker!r}; tail={bytes(output[-1500:])!r}")
        ready_fds, _, _ = select.select([proc.stdout], [], [], min(remaining, 0.2))
        if ready_fds:
            chunk = os.read(proc.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError(f"QEMU serial EOF before {marker!r}")
            output.extend(chunk)
        elif proc.poll() is not None:
            raise RuntimeError(f"QEMU exited {proc.returncode} before {marker!r}")
        text = bytes(output)
        if any(flag.encode() in text for flag in FORBIDDEN):
            raise RuntimeError("failure line on serial")


def wait_spawn(proc: subprocess.Popen, output: bytearray, name: str, deadline: float, start: int = 0) -> int:
    """Wait for the whole line that says a program started; its pid. Lines
    of other programs may come before it, and half of it by itself."""
    marker = f"WOLFOS_APP_SPAWN name={name} pid=".encode()
    wait_for(proc, output, marker, deadline, start=start)
    at = output.index(marker, start)
    wait_for(proc, output, b"\n", deadline, start=at)
    line = bytes(output[at:output.index(b"\n", at)])
    found = re.match(re.escape(marker) + rb"(\d+) frames=\d+", line)
    if not found:
        raise ValueError(f"not a program's start: {line!r}")
    return int(found[1])


def main() -> int:
    # --no-network-adapter: QEMU gets no network adapter at all, and the
    # desktop must run just the same.
    options = sys.argv[2:]
    no_adapter = "--no-network-adapter" in options
    connected = "--connected-qmp" in options
    # --x2apic: the x2apic-handover ISO, whose processors the bootloader puts
    # in x2APIC mode, on a QEMU whose TCG emulates it (ADR-0601): the one in
    # WOLFOS_QEMU_X2APIC, as QEMU 8.2's does not.
    x2apic = "--x2apic" in options
    if (len(sys.argv) < 2 or len(set(options)) != len(options)
            or any(option not in ("--no-network-adapter", "--connected-qmp", "--x2apic") for option in options)
            or not Path(sys.argv[1]).is_file()):
        print("Usage: qemu_desktop_session_smoke.py NORMAL_ISO [--no-network-adapter] [--connected-qmp] [--x2apic]")
        return 2
    qemu = "qemu-system-x86_64"
    if x2apic:
        qemu = os.environ.get("WOLFOS_QEMU_X2APIC", "")
        if not qemu or not Path(qemu).is_file():
            print("FAIL: --x2apic needs WOLFOS_QEMU_X2APIC, a qemu-system-x86_64 whose TCG emulates x2APIC (9.0 or later)")
            return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-desktop-session-") as tmp:
        qmp_path = Path(tmp) / "qmp.sock"
        shot = Path(tmp) / "screen.ppm"
        cmd = [qemu, "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std",
               "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
               "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
               "-action", "panic=shutdown"]
        host = guest = None
        if connected:
            from qemu_wolfdisplay_dual_head_smoke import connected_loopback
            host, guest = connected_loopback()
            cmd += ["-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}",
                    "-mon", "chardev=wolfqmp,mode=control"]
        else:
            cmd += ["-qmp", f"unix:{qmp_path},server=on,wait=off"]
        if no_adapter:
            cmd += ["-nic", "none"]
        if x2apic:
            # QEMU's firmware files live with the distribution's QEMU.
            cmd += ["-cpu", "max", "-L", "/usr/share/seabios", "-L", "/usr/share/qemu"]
        try:
            proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, bufsize=0,
                                    pass_fds=(guest.fileno(),) if guest else ())
        except OSError as exc:
            if host: host.close()
            print(f"cannot start qemu-system-x86_64: {exc}")
            return 2
        finally:
            if guest: guest.close()
        deadline = time.monotonic() + TIMEOUT
        output = bytearray()
        qmp = None
        try:
            qmp = Qmp(host if host else qmp_path, deadline)
            wait_for(proc, output, b"WOLFOS_DESKTOP_READY ", deadline)
            wait_for(proc, output, b"focus=terminal\r\n", deadline)
            if x2apic:
                text = bytes(output).decode(errors="replace")
                if ("WOLFOS_LAPIC_X2APIC_OK id=0 " not in text
                        or "WOLFOS_LAPIC_ID_OK cpus=2 verified=2 base=0xfee00000 x2apic=2 " not in text
                        or "WOLFOS_SMP_DESKTOP_PREPARED ok=1 cpus=2 aps=1" not in text):
                    raise RuntimeError("the processors were not in x2APIC mode, or the desktop did not use the AP")
                print("PASS: both processors in x2APIC mode, through MSRs; the desktop uses the AP")
            r = ready(bytes(output).decode(errors="replace"))
            qmp.keys("m", "e", "m", "ret")
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=mem\r\n", deadline)
            print("PASS: typed mem on the PS/2 keyboard and the shell ran it")
            # Each command has to appear after its own input. In particular,
            # the second help marker cannot reuse the first help's evidence.
            for names, command in [
                (("c", "p", "x", "left", "delete", "u", "ret"), "cpu"),
                # h matches help AND halt: first Tab must do nothing.
                # After e, the unique he prefix completes to help.
                (("h", "tab", "e", "tab", "ret"), "help"),
                (("up", "ret"), "help"),
                # The normal desktop uses Turkish Q, where the physical
                # US apostrophe key emits dotted ASCII i.
                (("p", "c", "apostrophe", "up", "down", "ret"), "pci"),
                (("d", "e", "v", "apostrophe", "c", "e", "s", "ret"), "devices"),
                (("c", "l", "e", "a", "r", "ret"), "clear"),
                (("f", "o", "n", "t", "ret"), "font"),
            ]:
                start = len(output)
                qmp.keys(*names)
                marker = f"WOLFOS_DESKTOP_COMMAND name={command}\r\n".encode()
                wait_for(proc, output, marker, deadline, start=start)
                print(f"PASS: PS/2 {' '.join(names)} ran {command}")
            for (name, dx, dy), window in zip(plan(r), (1, 2)):
                qmp.send(*rel(dx, dy))
                qmp.send(button(True))
                qmp.send(button(False))
                wait_for(proc, output, f"WOLFOS_DESKTOP_FOCUS window={window}\r\n".encode(), deadline)
                print(f"PASS: a click on the {name} took the focus")
            # Left GUI's make must reach the desktop before the press: the
            # two ports feed separate queues, so give the keyboard a moment.
            qmp.send(key("meta_l", True))
            time.sleep(0.3)
            qmp.send(button(True))
            qmp.send(*rel(*DRAG))
            qmp.send(button(False))
            time.sleep(0.3)
            qmp.send(key("meta_l", False))
            moved = f"WOLFOS_DESKTOP_MOVED window=2 x={r.tx + DRAG[0]} y={r.ty + DRAG[1]}\r\n"
            wait_for(proc, output, moved.encode(), deadline)
            print("PASS: Left GUI and a drag moved the terminal")
            # The last repaint is shown before the marker is printed.
            qmp.execute("screendump", filename=str(shot))
            print("PASS: " + check_screen(shot.read_bytes(), r, taskbar_colour(TASKBAR_SOURCE.read_text())))
            # Alt-Tab to WolfMonitor, drag it by its title bar, check the
            # frames on screen, then Alt-Tab back to the terminal.
            colours = frame_colours(FRAME_SOURCE.read_text())
            start = len(output)
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "alt"}, {"type": "qcode", "data": "tab"}])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FOCUS window=3\r\n", deadline, start=start)
            print("PASS: Alt-Tab focused WolfMonitor")
            px, py = r.centre[0] + DRAG[0], r.centre[1] + DRAG[1]
            tx, ty = monitor_title(r)
            qmp.send(*rel(tx - px, ty - py))
            qmp.send(button(True))
            qmp.send(*rel(*MONITOR_DRAG))
            qmp.send(button(False))
            moved = f"WOLFOS_DESKTOP_MOVED window=3 x={r.mx + MONITOR_DRAG[0]} y={r.my + MONITOR_DRAG[1]}\r\n"
            wait_for(proc, output, moved.encode(), deadline, start=start)
            print("PASS: a title bar drag moved WolfMonitor")
            qmp.execute("screendump", filename=str(shot))
            print("PASS: " + check_frames(shot.read_bytes(), r, colours))
            start = len(output)
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "alt"}, {"type": "qcode", "data": "tab"}])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FOCUS window=2\r\n", deadline, start=start)
            print("PASS: Alt-Tab returned to WolfTerminal")
            # The taskbar launches WolfSettings; its keys switch the layout
            # and the pointer speed; its close button closes it.
            pointer = (tx + MONITOR_DRAG[0], ty + MONITOR_DRAG[1])

            def click(at: tuple[int, int], marker: bytes) -> None:
                nonlocal pointer
                begin = len(output)
                qmp.send(*rel(at[0] - pointer[0], at[1] - pointer[1]))
                qmp.send(button(True))
                qmp.send(button(False))
                pointer = at
                wait_for(proc, output, marker, deadline, start=begin)

            click(taskbar_point(r, 2), b"WOLFOS_DESKTOP_WINDOW app=4 state=open\r\n")
            print("PASS: the taskbar launched WolfSettings")
            qmp.execute("screendump", filename=str(shot))
            print("PASS: " + check_settings(shot.read_bytes(), r, colours,
                                            focused_button_colour(TASKBAR_SOURCE.read_text())))
            for keys, marker, speed in [(("right",), b"WOLFOS_DESKTOP_LAYOUT name=us\r\n", 1),
                                        (("down", "right"), b"WOLFOS_DESKTOP_POINTER_SPEED value=2\r\n", 2),
                                        (("left",), b"WOLFOS_DESKTOP_POINTER_SPEED value=1\r\n", 1)]:
                begin = len(output)
                qmp.keys(*keys)
                wait_for(proc, output, marker, deadline, start=begin)
                saved = f"WOLFOS_DESKTOP_SETTINGS_SAVED file=settings.conf layout=us speed={speed}\r\n"
                wait_for(proc, output, saved.encode(), deadline, start=begin)
            print("PASS: WolfSettings switched the layout to US and the pointer speed to 2x and back, "
                  "each change written to WolfFS")
            close = (r.sx - FRAME_OFFSET[0] + 242 - CLOSE_FROM_RIGHT, r.sy - FRAME_OFFSET[1] + CLOSE_Y)
            click(close, b"WOLFOS_DESKTOP_WINDOW app=4 state=closed\r\n")
            print("PASS: the close button closed WolfSettings")
            click(taskbar_point(r, 1), b"WOLFOS_DESKTOP_FOCUS window=3\r\n")
            click(taskbar_point(r, 1), b"WOLFOS_DESKTOP_WINDOW app=3 state=minimized\r\n")
            click(taskbar_point(r, 1), b"WOLFOS_DESKTOP_WINDOW app=3 state=open\r\n")
            print("PASS: WolfMonitor's taskbar button focused, minimised and restored it")
            begin = len(output)
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "alt"}, {"type": "qcode", "data": "tab"}])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FOCUS window=2\r\n", deadline, start=begin)
            # Maximise WolfTerminal, look at it, put it back, then shrink
            # it by its grip strip.
            frame = (r.tx + DRAG[0] - FRAME_OFFSET[0], r.ty + DRAG[1] - FRAME_OFFSET[1])
            outer = (TERMINAL_GRID[0] * CELL[0] + 2 * FRAME_OFFSET[0],
                     TERMINAL_GRID[1] * CELL[1] + FRAME_OFFSET[1] + GRIP)
            click((frame[0] + outer[0] - MAXIMIZE_FROM_RIGHT, frame[1] + CLOSE_Y),
                  f"WOLFOS_DESKTOP_MOVED window=2 x={FRAME_OFFSET[0]} y={BELOW_STATUS + FRAME_OFFSET[1]}\r\n".encode())
            print("PASS: the maximise button filled the work area with WolfTerminal")
            qmp.execute("screendump", filename=str(shot))
            print("PASS: " + check_maximized(shot.read_bytes(), r, colours, taskbar_colour(TASKBAR_SOURCE.read_text())))
            maximised_width = maximized_grid(r)[0] * CELL[0] + 2 * FRAME_OFFSET[0]
            click((maximised_width - MAXIMIZE_FROM_RIGHT, BELOW_STATUS + CLOSE_Y),
                  f"WOLFOS_DESKTOP_MOVED window=2 x={r.tx + DRAG[0]} y={r.ty + DRAG[1]}\r\n".encode())
            print("PASS: the maximise button put WolfTerminal back")
            grip = (frame[0] + outer[0] - 3, frame[1] + outer[1] - 2)
            begin = len(output)
            qmp.send(*rel(grip[0] - pointer[0], grip[1] - pointer[1]))
            qmp.send(button(True))
            qmp.send(*rel(*GRIP_DRAG))
            qmp.send(button(False))
            pointer = (grip[0] + GRIP_DRAG[0], grip[1] + GRIP_DRAG[1])
            resized = "WOLFOS_DESKTOP_RESIZE window=2 cols={} rows={} maximized=0\r\n".format(*GRIP_GRID)
            wait_for(proc, output, resized.encode(), deadline, start=begin)
            print("PASS: a grip drag resized WolfTerminal to {}x{}".format(*GRIP_GRID))
            # The launcher: a Left GUI tap opens it, Enter launches from it,
            # the Wolf button opens it again, Escape closes it.
            begin = len(output)
            qmp.keys("meta_l")
            wait_for(proc, output, b"WOLFOS_DESKTOP_LAUNCHER state=open\r\n", deadline, start=begin)
            print("PASS: a Left GUI tap opened the launcher")
            begin = len(output)
            qmp.keys("down", "down", "ret")
            wait_for(proc, output, b"WOLFOS_DESKTOP_WINDOW app=4 state=open\r\n", deadline, start=begin)
            print("PASS: the launcher launched WolfSettings")
            click(start_point(r), b"WOLFOS_DESKTOP_LAUNCHER state=open\r\n")
            qmp.execute("screendump", filename=str(shot))
            print("PASS: " + check_launcher(shot.read_bytes(), r, focused_button_colour(TASKBAR_SOURCE.read_text())))
            begin = len(output)
            qmp.keys("esc")
            wait_for(proc, output, b"WOLFOS_DESKTOP_LAUNCHER state=closed\r\n", deadline, start=begin)
            print("PASS: Escape closed the launcher")
            click(taskbar_point(r, 3), b"WOLFOS_DESKTOP_WINDOW app=7 state=open\r\n")
            print("PASS: the taskbar launched WolfFiles")
            begin = len(output)
            qmp.keys("ret", "down", "ret")
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILE_OPENED path=docs/readme.txt ", deadline, start=begin)
            print("PASS: WolfFiles read docs/readme.txt from WolfFS, CRC checked")
            begin = len(output)
            # At the root: docs/, notes/, system/, hello.txt, settings.conf.
            qmp.keys("backspace", "backspace", "down", "down", "down", "delete", "delete")
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=6 ", deadline, start=begin)
            print("PASS: WolfFiles moved hello.txt to the trash in WolfFS transactions")
            begin = len(output)
            qmp.keys("t", "e", "e")
            # It takes no other key until it is done, which the next one shows:
            # back at the root, from its first entry docs/ to notes/.
            time.sleep(2)
            qmp.keys("down")
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=4 ", deadline, start=begin)
            print("PASS: WolfFiles emptied the trash step by step")
            begin = len(output)
            qmp.keys("ret", "e")
            wait_for(proc, output, b"WOLFOS_DESKTOP_WINDOW app=8 state=open\r\n", deadline, start=begin)
            print("PASS: E in WolfFiles opened notes/today.txt in WolfEditor")
            begin = len(output)
            qmp.keys(*EDITED)
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "ctrl"}, {"type": "qcode", "data": "s"}])
            wait_for(proc, output, b"WOLFOS_DESKTOP_EDITOR_SAVED path=notes/today.txt ", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=4 ", deadline, start=begin)
            print("PASS: Ctrl+S saved WolfEditor's text through WolfFS")
            begin = len(output)
            qmp.keys("esc")
            wait_for(proc, output, b"WOLFOS_DESKTOP_WINDOW app=8 state=closed\r\n", deadline, start=begin)
            print("PASS: Escape closed the saved file in WolfEditor")
            begin = len(output)
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "alt"}, {"type": "qcode", "data": "tab"}])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FOCUS window=2\r\n", deadline, start=begin)
            # File commands on the same volume (ADR-0339), on the US layout
            # WolfSettings chose.
            begin = len(output)
            qmp.keys(*FILE_COMMANDS[0])
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=mkdir\r\n", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=4 ", deadline, start=begin)
            begin = len(output)
            qmp.keys(*FILE_COMMANDS[1])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=5 ", deadline, start=begin)
            print("PASS: the terminal's mkdir and cp changed WolfFS")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[0])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=hello ", deadline, start=begin)
            print("PASS: run hello ran an ELF program at CPL3 and it exited")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[1])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=fault ", deadline, start=begin)
            print("PASS: run fault was stopped by its page fault and the desktop went on")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[2])
            wait_for(proc, output, b"WOLFOS_APP_SPAWN name=spin ", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=run\r\n", deadline, start=begin)
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[3])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=count ", deadline, start=begin)
            print("PASS: count ran to its end while spin never yielded: the clock preempts")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[4])
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=ps\r\n", deadline, start=begin)
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[11])
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=nice\r\n", deadline, start=begin)
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[5])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=spin ", deadline, start=begin)
            print("PASS: kill ended spin and returned its frames")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[6])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=6 ", deadline, start=begin)
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[7])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=hello pid=5 ", deadline, start=begin)
            print("PASS: hello ran again, loaded as an ELF file from WolfFS")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[8])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=reader ", deadline, start=begin)
            print("PASS: reader read docs/readme.txt through OPEN, READ and CLOSE")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[9])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=reader pid=7 ", deadline, start=begin)
            print("PASS: reader read the file named by its argument")
            begin = len(output)
            qmp.keys(*RUN_COMMANDS[10])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=note ", deadline, start=begin)
            print("PASS: note saved its words in its own folder and read them back")
            # paint (ADR-0349): installed on WolfFS, run from there, with a
            # window of its own.
            begin = len(output)
            qmp.keys(*PAINT_COMMANDS[0])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=8 ", deadline, start=begin)
            begin = len(output)
            qmp.keys(*PAINT_COMMANDS[1])
            wait_for(proc, output, b"WOLFOS_APP_WINDOW pid=9 ", deadline, start=begin)
            print("PASS: paint, loaded from WolfFS, opened a window of its own")
            qmp.keys("b")
            # Its box is drawn once paint reads the key: look a few times.
            for _ in range(20):
                time.sleep(0.5)
                qmp.execute("screendump", filename=str(shot))
                try:
                    seen = check_paint_screen(shot.read_bytes(), r)
                    break
                except ValueError as exc:
                    seen = exc
            if isinstance(seen, ValueError):
                raise seen
            print("PASS: " + seen)
            begin = len(output)
            qmp.keys("q")
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=paint pid=9 ", deadline, start=begin)
            print("PASS: Q closed paint's window and paint exited")
            begin = len(output)
            qmp.keys(*PAINT_COMMANDS[2])
            wait_for(proc, output, b"WOLFOS_APP_WINDOW pid=10 ", deadline, start=begin)
            begin = len(output)
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "alt"}, {"type": "qcode", "data": "tab"}])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FOCUS window=2\r\n", deadline, start=begin)
            begin = len(output)
            qmp.keys(*PAINT_COMMANDS[3])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=paint pid=10 ", deadline, start=begin)
            print("PASS: kill ended paint and its window was closed for it")
            begin = len(output)
            qmp.keys(*HEAP_COMMAND)
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=heap ", deadline, start=begin)
            print("PASS: heap mapped, protected and unmapped pages, and its pages went back")
            begin = len(output)
            qmp.keys(*PORT_COMMANDS[0])
            wait_for(proc, output, b"WOLFOS_APP_SPAWN name=pingd ", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=run\r\n", deadline, start=begin)
            begin = len(output)
            qmp.keys(*PORT_COMMANDS[1])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=ping ", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=pingd ", deadline, start=begin)
            print("PASS: ping found pingd's port by name and got its answer")
            begin = len(output)
            qmp.keys(*CINFO_COMMAND)
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=cinfo ", deadline, start=begin)
            print("PASS: cinfo, a C program, read, seeked, listed, allocated and exited")
            begin = len(output)
            qmp.keys(*LS_COMMAND)
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=ls ", deadline, start=begin)
            begin = len(output)
            qmp.keys(*RINFO_COMMAND)
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=rinfo ", deadline, start=begin)
            print("PASS: ls (C) and rinfo (Rust) ran and exited 0")
            begin = len(output)
            qmp.keys(*PLOT_COMMANDS[0])
            wait_for(proc, output, b"WOLFOS_DESKTOP_FILES_CHANGED files=9 ", deadline, start=begin)
            begin = len(output)
            qmp.keys(*PLOT_COMMANDS[1])
            wait_for(proc, output, PLOT_WINDOW.encode(), deadline, start=begin)
            time.sleep(1)
            begin = len(output)
            qmp.keys("q")
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=plot ", deadline, start=begin)
            print("PASS: plot, multi-page C program loaded from WolfFS, drew its window and quit")
            begin = len(output)
            qmp.keys(*SHARE_COMMANDS[0])
            wait_for(proc, output, b"WOLFOS_APP_SPAWN name=board ", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=run\r\n", deadline, start=begin)
            begin = len(output)
            qmp.keys(*SHARE_COMMANDS[1])
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=peek ", deadline, start=begin)
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=board ", deadline, start=begin)
            print("PASS: peek (Rust) read board's (C) shared page read-only and both exited")
            begin = len(output)
            qmp.keys(*CUBE_COMMAND)
            wait_for(proc, output, CUBE_WINDOW.encode(), deadline, start=begin)
            for _ in range(20):
                time.sleep(0.5)
                qmp.execute("screendump", filename=str(shot))
                try:
                    seen = check_cube_screen(shot.read_bytes(), r)
                    break
                except ValueError as exc:
                    seen = exc
            if isinstance(seen, ValueError):
                raise seen
            print("PASS: " + seen)
            begin = len(output)
            qmp.keys("q")
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=cube ", deadline, start=begin)
            print("PASS: cube, a Rust program, drew a textured cube in 3D and quit on Q")
            begin = len(output)
            qmp.keys(*GALLERY_COMMAND)
            wait_for(proc, output, GALLERY_WINDOW.encode(), deadline, start=begin)
            for _ in range(20):
                time.sleep(0.5)
                qmp.execute("screendump", filename=str(shot))
                try:
                    seen = check_gallery_screen(shot.read_bytes(), r)
                    break
                except ValueError as exc:
                    seen = exc
            if isinstance(seen, ValueError):
                raise seen
            print("PASS: " + seen)
            begin = len(output)
            qmp.keys("q")
            wait_for(proc, output, b"WOLFOS_APP_EXIT name=gallery ", deadline, start=begin)
            print("PASS: gallery, a Rust program, drew its WolfGPU image three times and quit on Q")
            qmp.keys("p", "o", "w", "e", "r", "o", "f", "f", "ret")
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=poweroff\r\n", deadline)
            qmp.drain()
            proc.wait(timeout=max(1.0, deadline - time.monotonic()))
            output.extend(proc.stdout.read())
        except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as exc:
            print(f"FAIL: {exc}")
            print(bytes(output[-4000:]).decode(errors="replace"))
            return 1
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            if qmp:
                qmp.stream.close()
                qmp.sock.close()
            elif host:
                host.close()
        text = bytes(output).decode(errors="replace")
        print(text)
        for event in qmp.events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        try:
            print("PASS: " + validate(text, qmp.events, proc.returncode, "none" if no_adapter else "some"))
        except ValueError as exc:
            print(f"FAIL: {exc}")
            print(proc.stderr.read().decode(errors="replace"))
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
