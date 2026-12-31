#!/usr/bin/env python3
"""What the desktop looks like and how it is laid out (ADR-0620), for the
emulator tests that click on it and look at it.

Colours come from the theme's own table in model/src/theme.rs and measures
from the kernel's sources, so a test follows a deliberate change of the
design and still fails when the machine shows something else."""
import atexit
import functools
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
THEME = (ROOT / "model" / "src" / "theme.rs").read_text()
FRAME = (ROOT / "kernel" / "src" / "window_frame.rs").read_text()
TASKBAR = (ROOT / "kernel" / "src" / "taskbar.rs").read_text()
LAUNCHER = (ROOT / "kernel" / "src" / "launcher.rs").read_text()
SETTINGS = (ROOT / "kernel" / "src" / "wolf_settings.rs").read_text()
FILES = (ROOT / "kernel" / "src" / "wolf_files_look.rs").read_text()
WINDOWS = (ROOT / "kernel" / "src" / "terminal_window.rs").read_text()
RENDER = (ROOT / "kernel" / "src" / "terminal_render.rs").read_text()


def rgb(value: int) -> tuple[int, int, int]:
    return (value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF


def number(source: str, name: str) -> int:
    """The one constant `name` of a Rust source that is a plain number."""
    found = re.findall(rf"^ *(?:pub )?const {name}: (?:u8|u32|i32|usize) = (\d+);", source, re.MULTILINE)
    if len(found) != 1:
        raise ValueError(f"{name} not published exactly once")
    return int(found[0])


def cell_of(source: str, name: str) -> tuple[int, int]:
    found = re.findall(rf"^const {name}: \(u32, u32\) = \((\d+), (\d+)\);", source, re.MULTILINE)
    if len(found) != 1:
        raise ValueError(f"{name} not published exactly once")
    return int(found[0][0]), int(found[0][1])


def tokens(theme: str, source: str = THEME) -> dict[str, tuple[int, int, int]]:
    """A theme's colours: NIGHT, DAY or STRONG."""
    body = re.findall(rf"^const {theme}: Tokens = Tokens \{{\n(.*?)^\}};", source, re.MULTILINE | re.DOTALL)
    if len(body) != 1:
        raise ValueError(f"{theme} not published exactly once")
    found = dict(re.findall(r"^    (\w+): 0x([0-9a-f_]+),$", body[0], re.MULTILINE))
    return {name: rgb(int(value.replace("_", ""), 16)) for name, value in found.items()}


def danger(theme: str, source: str = THEME) -> tuple[int, int, int]:
    """What a theme has below a sign that ends something."""
    body = source.split(f"const {theme}: Tokens = ", 1)[1].split("};", 1)[0]
    return rgb(int(re.findall(r"^    danger: \(0x([0-9a-f_]+), ", body, re.MULTILINE)[0].replace("_", ""), 16))


def accent(name: str, light: bool = False, source: str = THEME) -> tuple[int, int, int]:
    """An accent colour, on a dark or on a light theme."""
    found = re.findall(rf"^            Self::{name} => \(0x([0-9a-f_]+), 0x([0-9a-f_]+)\),$", source, re.MULTILINE)
    if len(found) != 1:
        raise ValueError(f"accent {name} not published exactly once")
    return rgb(int(found[0][light].replace("_", ""), 16))


def between(low: tuple[int, int, int], high: tuple[int, int, int], part: int) -> tuple[int, int, int]:
    """`part` 255ths of the way from one colour to another, as `between` in
    model/src/paint/shape.rs."""
    return tuple((a * (255 - part) + b * part + 127) // 255 for a, b in zip(low, high))


# How far from a window its shadow is seen.
SHADOW = sum(map(int, re.findall(r"^pub const SHADOW: \(\w+, \w+\) = \((\d+), (\d+)\);", THEME, re.MULTILINE)[0])) + 2
# How much of a bar's own colour is seen, of 255.
GLASS = int(re.findall(r"clear\(bar, 0x([0-9a-f]+)\)", THEME)[0], 16)
NIGHT, DAY, STRONG = (tokens(name) for name in ("NIGHT", "DAY", "STRONG"))
AMBER = accent("Amber")
DANGER = danger("NIGHT")
# A frame's title bar, the focused window's and the others'.
ACTIVE, INACTIVE = NIGHT["raised"], NIGHT["surface"]
# The focused window's button on the taskbar.
FOCUSED = between(NIGHT["raised"], AMBER, 70)
# Behind the letters of WolfTerminal.
TERMINAL = NIGHT["sunk"]
# The colour of its letters.
LETTERS = rgb(int(re.search(r"pub const NIGHT: \[u32; 16\] = \[(?:\s*0x\w+,){7}\s*0x(\w+),", RENDER).group(1).replace("_", ""), 16))

# Frames: the content is OFFSET from its frame's corner, a strip of GRIP
# below it.
TITLE_H, GRIP, BUTTON = number(FRAME, "TITLE_H"), number(FRAME, "GRIP"), number(FRAME, "BUTTON")
BUTTON_GAP = number(FRAME, "BUTTON_GAP")
BORDER = number(FRAME, "BORDER")
OFFSET = (BORDER, TITLE_H)
# The middle of a frame's buttons, from its right edge and its top.
CLOSE_FROM_RIGHT = BORDER + BUTTON_GAP + BUTTON // 2
MAXIMIZE_FROM_RIGHT = CLOSE_FROM_RIGHT + BUTTON_GAP + BUTTON
MINIMIZE_FROM_RIGHT = MAXIMIZE_FROM_RIGHT + BUTTON_GAP + BUTTON
BUTTON_MIDDLE = TITLE_H // 2
# Where a title bar shows its plain colour: above the letters, right of the
# round corner and left of the buttons.
TITLE_PLAIN = (40, 3)

# The bars at the top and the bottom.
STATUS_H = 32
TASKBAR_H = number(TASKBAR, "HEIGHT")
TASK_W, TASK_WIDE, TASK_GAP = number(TASKBAR, "BUTTON_W"), number(TASKBAR, "WIDE_BUTTON_W"), number(TASKBAR, "GAP")
WIDE_BAR = number(TASKBAR, "WIDE_BAR")
START_W = number(TASKBAR, "START_W")

# The cells of WolfTerminal and WolfEditor, and of the other windows on a
# canvas with room and on a small one.
# From WolfTerminal's text to the edges of its window's inside; WolfFiles' rows
# and the others' have as much above and below.
PAPER = tuple(map(int, re.search(r"const PAPER: \(u32, u32\) = \((\d+), (\d+)\);", WINDOWS).groups()))
EVEN, AIRY, TIGHT = cell_of(WINDOWS, "EVEN"), cell_of(WINDOWS, "AIRY"), (6, 10)
ROOMY = (1000, 700)
SETTINGS_COLS = number(SETTINGS, "COLS")
# Around the cells of a menu, and from it to the screen's edge.
MENU_MARGIN = 4
# The columns WolfFiles has for its places, left of the list.
FILES_SIDE = number(FILES, "SIDE")


# Where the inside of a program's first window begins, and that of a window
# over another one: so far from the edge and below the bar at the top.
PROGRAM = (68 + BORDER, STATUS_H + 48 + TITLE_H)
SCREEN_TOP = STATUS_H + TITLE_H


def whole_window(height: int) -> int:
    """How high the inside of a window is that is as large as the screen."""
    return height - STATUS_H - TASKBAR_H - TITLE_H - GRIP


def launcher_entries(source: str = LAUNCHER) -> int:
    """How many entries the launcher has, read from its source."""
    found = re.findall(r"^pub const ENTRIES: \[\(&\[u8\], Entry\); (\d+)\] = \[", source, re.MULTILINE)
    if len(found) != 1:
        raise ValueError("launcher entries not published exactly once")
    return int(found[0])


# A heading, the entries, and the row of places.
LAUNCHER_GRID = (number(LAUNCHER, "COLS"), 2 + launcher_entries())


def sheet_cell(width: int, height: int) -> tuple[int, int]:
    """The cells of the desktop's own windows on a canvas of this size."""
    return AIRY if width >= ROOMY[0] and height >= ROOMY[1] else TIGHT


def terminal_grid(width: int, height: int) -> tuple[int, int]:
    """The grid WolfTerminal opens with, as `first_size` chooses it."""
    work = height - STATUS_H - TASKBAR_H
    cols = min(max(width * 9 // 20 // EVEN[0], 100), 132)
    rows = min(max(work * 3 // 5 // EVEN[1], 5), 50)
    return min(cols, (width - 2 * BORDER - 2 * PAPER[0]) // EVEN[0]), rows


def inside(grid: tuple[int, int], cell: tuple[int, int] = EVEN) -> tuple[int, int]:
    """How large the inside of WolfTerminal's window is around its cells."""
    return tuple(count * size + 2 * room for count, size, room in zip(grid, cell, PAPER))


def launcher_box(width: int, height: int) -> tuple[int, int, int, int]:
    """Where the launcher is: its left, its top, its width and its height."""
    cell = sheet_cell(width, height)
    w, h = (cells * size + 2 * MENU_MARGIN for cells, size in zip(LAUNCHER_GRID, cell))
    return width - MENU_MARGIN - w, height - TASKBAR_H - h, w, h


def launcher_row(width: int, height: int, row: int) -> tuple[int, int]:
    """The middle of a row of the launcher: the heading is row 0."""
    left, top, w, _ = launcher_box(width, height)
    cell = sheet_cell(width, height)
    return left + w // 2, top + MENU_MARGIN + row * cell[1] + cell[1] // 2


def taskbar_button(width: int, height: int, index: int) -> tuple[int, int]:
    """A point inside a button of the taskbar."""
    return TASK_GAP + index * ((TASK_WIDE if width >= WIDE_BAR else TASK_W) + TASK_GAP) + 20, height - TASKBAR_H // 2


def start_button(width: int, height: int) -> tuple[int, int]:
    """A point inside the Wolf button."""
    return width - TASK_GAP - START_W + 10, height - TASKBAR_H // 2


def near(one: tuple[int, int, int], other: tuple[int, int, int], most: int) -> bool:
    return max(abs(a - b) for a, b in zip(one, other)) <= most


def is_ground(at, point: tuple[int, int], beside: tuple[int, int], most: int = 10) -> bool:
    """Whether a pixel shows what is behind all windows: as good as the pixel
    `beside` it that no window has covered, and no colour windows are made
    of. The land behind them is drawn in slow slopes of colour."""
    here = at(*point)
    return here not in (NIGHT["bar"], NIGHT["surface"], NIGHT["raised"], NIGHT["sunk"]) and near(here, at(*beside), most)


def is_bar(colour: tuple[int, int, int], theme: dict = NIGHT) -> bool:
    """Whether a pixel is a bar's, of which a little of what is behind it is
    seen."""
    return near(colour, theme["bar"], 6)


@functools.cache
def ground_tool() -> Path:
    """scripts/desktop_ground.rs, built once for this run."""
    work = Path(tempfile.mkdtemp(prefix="wolfos-ground-"))
    atexit.register(shutil.rmtree, work, ignore_errors=True)
    for source, more in (("model/src/lib.rs", ["--crate-type", "lib", "--crate-name", "wolfos_model",
                                               "-o", str(work / "libwolfos_model.rlib")]),
                         ("scripts/desktop_ground.rs", ["--extern", f"wolfos_model={work}/libwolfos_model.rlib", "-o", str(work / "ground")])):
        subprocess.run(["rustc", "--edition=2024", "-O", *more, str(ROOT / source)], check=True)
    return work / "ground"


@functools.lru_cache(maxsize=4)
def ground(width: int, height: int, percent: int, bars: bool = True) -> bytes:
    """What a screen of these pixels shows with no window open, three bytes to
    a pixel, worked out here from the same source as the kernel."""
    more = [STATUS_H, TASKBAR_H] if bars else []
    out = subprocess.run([str(ground_tool()), *map(str, (width, height, percent, *more))], check=True, stdout=subprocess.PIPE).stdout
    if len(out) != width * height * 3:
        raise ValueError("the ground is not of the size asked for")
    return out


def notices(width: int, height: int, percent: int, texts: list[str]) -> list[bytes]:
    """The bar at the top of such a screen with each of these notices in it
    after the word that says it is one, and with neither signs nor a clock at its end."""
    more = [width, height, percent, STATUS_H, TASKBAR_H, number(WINDOWS, "STATUS_EM")]
    out = subprocess.run([str(ground_tool()), *map(str, more), *texts], check=True, stdout=subprocess.PIPE).stdout
    size = len(out) // len(texts)
    return [out[at:at + size] for at in range(0, len(out), size)]


def lines(width: int, em: int, texts: list[str]) -> list[bytes]:
    """Each of these in the middle of a card this wide and 40 high, in bold
    letters of `em` tenths of a unit."""
    out = subprocess.run([str(ground_tool()), "line", str(width), str(em), *texts], check=True, stdout=subprocess.PIPE).stdout
    size = width * 40 * 3
    return [out[at:at + size] for at in range(0, len(out), size)]
