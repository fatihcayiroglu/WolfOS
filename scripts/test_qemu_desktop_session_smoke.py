"""Strict evidence tests for the normal boot's desktop session smoke."""
import re
import subprocess
import sys
import time
import unittest

from qemu_desktop_session_smoke import (
    wait_spawn,
    ARROW_FILL, ARROW_OUTLINE, BACKGROUND, DRAG, FRAME_SOURCE, MONITOR_DRAG, STATUS_Y, TASKBAR_SOURCE,
    check_frames, check_maximized, check_screen, check_settings, focused_button_colour, frame_colours,
    maximized_grid, monitor_title, taskbar_colour, BELOW_STATUS, CELL, GRIP, TERMINAL_BG,
    check_launcher, launcher_corner, start_point, SELECTED,
    check_files_line, seeded_size, WOLF_FILES_SOURCE, launcher_entries, LAUNCHER_SOURCE, EDITED,
    plan, ppm, ready, taskbar_point, validate, check_apps, check_paint_screen, PAINT_BLUE, PAINT_STRIP,
    rel, strides, MOST_MOTION, check_cube_screen, cube_colours, CUBE_BACKGROUND, check_gallery_screen, GALLERY_DISC, GALLERY_RING,
    GALLERY_BACKGROUND, check_smp, check_recall, SMP_ONLINE, SMP_PREPARED,
)

READY_LINE = ("WOLFOS_DESKTOP_READY width=800 height=600 at=0,0 terminal=100,116 monitor=587,52 settings=320,185 "
              "keyboard=ps2-irq1 pointer=ps2-irq12 layout=tr-q focus=terminal")
VIEWPORT_LINE = "WOLFOS_DESKTOP_VIEWPORT logical=800x600 framebuffer=800x600 physical=0,0:800x600 pitch=3200"

INPUT_LINE = ("WOLFOS_DESKTOP_INPUT keyboard_irqs=92 keyboard_eois=92 keyboard_dropped=0 keyboard_lost=0 "
              "mouse_irqs=33 mouse_eois=33 mouse_dropped=0 mouse_lost=0 mouse_resync=0 mouse_overflow=0")
SHUTDOWN = [{"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-shutdown"}}]


FILES_LINE = "WOLFOS_DESKTOP_FILES volume=wolffs storage=ram generation=8 files=4 free_kib=4092"
README = seeded_size(WOLF_FILES_SOURCE.read_text(), "docs/readme.txt")
TODAY = seeded_size(WOLF_FILES_SOURCE.read_text(), "notes/today.txt")


HELLO = ("WOLFOS_APP_EXIT name=hello pid=1 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=35 ticks=0 "
         "frames_freed=7 pmm_no_leak=1")
FAULT = "WOLFOS_APP_FAULT name=fault pid=2 vector=14 error=0x4 rip=0x8000401026 cpl=3"
FAULT_EXIT = ("WOLFOS_APP_EXIT name=fault pid=2 exit=-1 cpl3=1 own_cr3=1 preemptive=1 syscalls=37 ticks=0 "
              "frames_freed=7 pmm_no_leak=1")
COUNT = ("WOLFOS_APP_EXIT name=count pid=4 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=47 ticks=0 "
         "frames_freed=7 pmm_no_leak=1")
SPIN = ("WOLFOS_APP_EXIT name=spin pid=3 exit=-9 cpl3=1 own_cr3=1 preemptive=1 syscalls=0 ticks=41 "
        "frames_freed=7 pmm_no_leak=1")
SPAWNS = ["WOLFOS_APP_SPAWN name=hello pid=1 frames=7", "WOLFOS_APP_SPAWN name=fault pid=2 frames=7",
          "WOLFOS_APP_SPAWN name=spin pid=3 frames=7", "WOLFOS_APP_SPAWN name=count pid=4 frames=7",
          "WOLFOS_APP_SPAWN name=hello pid=5 frames=7", "WOLFOS_APP_SPAWN name=reader pid=6 frames=7",
          "WOLFOS_APP_SPAWN name=reader pid=7 frames=7", "WOLFOS_APP_SPAWN name=note pid=8 frames=7",
          "WOLFOS_APP_SPAWN name=paint pid=9 frames=7", "WOLFOS_APP_SPAWN name=paint pid=10 frames=7",
          "WOLFOS_APP_SPAWN name=heap pid=11 frames=7", "WOLFOS_APP_SPAWN name=pingd pid=12 frames=7",
          "WOLFOS_APP_SPAWN name=ping pid=13 frames=7", "WOLFOS_APP_SPAWN name=cinfo pid=14 frames=7",
          "WOLFOS_APP_SPAWN name=ls pid=15 frames=7", "WOLFOS_APP_SPAWN name=rinfo pid=16 frames=7",
          "WOLFOS_APP_SPAWN name=plot pid=17 frames=9", "WOLFOS_APP_SPAWN name=board pid=18 frames=8",
          "WOLFOS_APP_SPAWN name=peek pid=19 frames=8", "WOLFOS_APP_SPAWN name=cube pid=20 frames=11",
          "WOLFOS_APP_SPAWN name=gallery pid=21 frames=10"]
FILE = "WOLFOS_APP_FILE path=apps/hello.elf bytes=12560"
READER_CALLS = 1 + (-(-README // 64) + 1) + README + 5
READER = (f"WOLFOS_APP_EXIT name=reader pid=6 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls={READER_CALLS} "
          "ticks=0 frames_freed=7 pmm_no_leak=1")
CLOSED = "WOLFOS_APP_FILES_CLOSED pid=6 files=1"
NOTE_CALLS = 1 + (-(-(TODAY + 5) // 64) + 1) + TODAY + 5 + 5
NOTE = (f"WOLFOS_APP_EXIT name=reader pid=7 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls={NOTE_CALLS} "
        "ticks=0 frames_freed=7 pmm_no_leak=1")
NOTE_CLOSED = "WOLFOS_APP_FILES_CLOSED pid=7 files=1"
PRIORITY = "WOLFOS_APP_PRIORITY pid=3 priority=high"
SAVED = "WOLFOS_APP_SAVED pid=8 path=data/note/note.txt bytes=11"
NOTE_EXIT = ("WOLFOS_APP_EXIT name=note pid=8 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=23 ticks=0 "
             "frames_freed=7 pmm_no_leak=1")
# paint (ADR-0349): loaded from WolfFS twice; the first run closes its own
# window and exits, the second is killed and its window closed for it.
PAINT_FILE = "WOLFOS_APP_FILE path=apps/paint.elf bytes=8840"
PAINT_WINDOW = "WOLFOS_APP_WINDOW pid=9 handle=0x101 width=240 height=160 title=Paint"
PAINT_EXIT = ("WOLFOS_APP_EXIT name=paint pid=9 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=28 ticks=0 "
              "frames_freed=7 pmm_no_leak=1")
PAINT_WINDOW_2 = "WOLFOS_APP_WINDOW pid=10 handle=0x201 width=240 height=160 title=Paint"
PAINT_CLOSED = "WOLFOS_APP_WINDOWS_CLOSED pid=10 windows=1"
PAINT_KILLED = ("WOLFOS_APP_EXIT name=paint pid=10 exit=-9 cpl3=1 own_cr3=1 preemptive=1 syscalls=4 ticks=0 "
                "frames_freed=7 pmm_no_leak=1")
MEMORY_LINE = "WOLFOS_DESKTOP_MEMORY free_frames=95115 volume_free_kib=4091"
HEAP_FREED = "WOLFOS_APP_HEAP_FREED pid=11 frames=24675"
# Every C and Rust program maps itself a stack: 16 pages, a table, a record.
STACKS = {pid: f"WOLFOS_APP_HEAP_FREED pid={pid} frames=18" for pid in (14, 15, 16, 17, 20, 21)}
PINGD_EXIT = ("WOLFOS_APP_EXIT name=pingd pid=12 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=5 ticks=0 "
              "frames_freed=7 pmm_no_leak=1")
PORTS_CLOSED = "WOLFOS_APP_PORTS_CLOSED pid=13 ports=1"
PING_EXIT = ("WOLFOS_APP_EXIT name=ping pid=13 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=10 ticks=0 "
             "frames_freed=7 pmm_no_leak=1")
LS_EXIT = ("WOLFOS_APP_EXIT name=ls pid=15 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=80 ticks=0 "
           "frames_freed=7 pmm_no_leak=1")
RINFO_EXIT = ("WOLFOS_APP_EXIT name=rinfo pid=16 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=150 ticks=0 "
              "frames_freed=7 pmm_no_leak=1")
PLOT_FILE = "WOLFOS_APP_FILE path=apps/plot.elf bytes=12688"
PLOT_WINDOW = "WOLFOS_APP_WINDOW pid=17 handle=0x301 width=320 height=200 title=Plot"
PLOT_EXIT = ("WOLFOS_APP_EXIT name=plot pid=17 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=40 ticks=3 "
             "frames_freed=9 pmm_no_leak=1")
BOARD_EXIT = ("WOLFOS_APP_EXIT name=board pid=18 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=60 ticks=0 "
              "frames_freed=8 pmm_no_leak=1")
PEEK_EXIT = ("WOLFOS_APP_EXIT name=peek pid=19 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=90 ticks=0 "
             "frames_freed=8 pmm_no_leak=1")
BOARD_HEAP = "WOLFOS_APP_HEAP_FREED pid=18 frames=18"
PEEK_HEAP = "WOLFOS_APP_HEAP_FREED pid=19 frames=18"
SHARED_FREED = "WOLFOS_APP_SHARED_FREED pid=18 frames=1"
CUBE_WINDOW = "WOLFOS_APP_WINDOW pid=20 handle=0x301 width=240 height=208 title=Cube"
CUBE_EXIT = ("WOLFOS_APP_EXIT name=cube pid=20 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=120 ticks=9 "
             "frames_freed=11 pmm_no_leak=1")
GALLERY_WINDOW = "WOLFOS_APP_WINDOW pid=21 handle=0x302 width=240 height=160 title=Gallery"
GALLERY_EXIT = ("WOLFOS_APP_EXIT name=gallery pid=21 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=32 ticks=0 "
                "frames_freed=10 pmm_no_leak=1")
CINFO_EXIT = ("WOLFOS_APP_EXIT name=cinfo pid=14 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=120 ticks=0 "
              "frames_freed=7 pmm_no_leak=1")
HEAP_EXIT = ("WOLFOS_APP_EXIT name=heap pid=11 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=29 ticks=0 "
             "frames_freed=7 pmm_no_leak=1")


MOVE = "WOLFOS_APP_MIGRATE pid=4 from=1 to=0"
SPIN_RECALL = "WOLFOS_APP_RECALL pid=3 cpu=1 why=kill"
SPIN_RECALLED = "WOLFOS_APP_RECALLED pid=3 cpu=1"
COUNT_ROUND = "WOLFOS_APP_SHOOTDOWN pid=4 targets=0x3 acked=0x3"


def placed(exit_row):
    """The lines the desktop logs right before `exit_row` (ADR-0361): where
    the program ran, then, for count, which moved from AP 1 to the BSP while
    spin held the AP and ran on both, the TLB round both acknowledged. spin
    ran in five slices, every other program in three."""
    name, pid = exit_row.split()[1:3]
    count = 5 if name == "name=spin" else 3
    if pid == "pid=4":
        return [f"WOLFOS_APP_CPU {name} {pid} cpu=0 ran=0x3 slices={count} migrations=1", COUNT_ROUND]
    return [f"WOLFOS_APP_CPU {name} {pid} cpu=1 ran=0x2 slices={count} migrations=0"]


def with_placement(rows):
    """`rows` as an SMP desktop logs them (ADR-0360, ADR-0361): its one AP
    prepared at boot and online before the first program, count moved to
    the BSP after it started, and each exit placed."""
    out = []
    for row in rows:
        if row == "WOLFOS_BOOT_OK":
            out.append(SMP_PREPARED)
        if row.startswith("WOLFOS_APP_SPAWN ") and SMP_ONLINE not in out:
            out.append(SMP_ONLINE)
        if row.startswith("WOLFOS_APP_EXIT name=spin "):
            # Killed while it ran on AP 1: called back first (ADR-0362).
            out += [SPIN_RECALL, SPIN_RECALLED]
        if row.startswith("WOLFOS_APP_EXIT "):
            out += placed(row)
        out.append(row)
        if row == "WOLFOS_APP_SPAWN name=count pid=4 frames=7":
            out.append(MOVE)
    return out


def log(*, ready_line=READY_LINE, events=None, input_line=INPUT_LINE, tail=None, files_line=FILES_LINE):
    rows = ["WOLFOS_PMM_AUDIT_OK total_frames=1", "WOLFOS_PCI_OK devices=6 displays=1 networks=1 storage=1",
            "WOLFOS_NETWORK_OFFLINE adapters=1 drivers=0", "WOLFOS_BOOT_OK"] + ([files_line] if files_line else []) + [ready_line, VIEWPORT_LINE]
    rows += events if events is not None else [
        "WOLFOS_DESKTOP_COMMAND name=mem",
        MEMORY_LINE,
        "WOLFOS_DESKTOP_COMMAND name=cpu",
        "WOLFOS_DESKTOP_COMMAND name=help",
        "WOLFOS_DESKTOP_COMMAND name=help",
        "WOLFOS_DESKTOP_COMMAND name=pci",
        "WOLFOS_DESKTOP_COMMAND name=devices",
        "WOLFOS_DESKTOP_COMMAND name=clear",
        "WOLFOS_DESKTOP_COMMAND name=font",
        "WOLFOS_DESKTOP_FOCUS window=1",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_MOVED window=2 x=60 y=100",
        "WOLFOS_DESKTOP_FOCUS window=3",
        "WOLFOS_DESKTOP_MOVED window=3 x=467 y=392",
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
        "WOLFOS_DESKTOP_RESIZE window=2 cols=133 rows=52 maximized=1",
        "WOLFOS_DESKTOP_MOVED window=2 x=1 y=48",
        "WOLFOS_DESKTOP_RESIZE window=2 cols=100 rows=40 maximized=0",
        "WOLFOS_DESKTOP_MOVED window=2 x=60 y=100",
        "WOLFOS_DESKTOP_RESIZE window=2 cols=80 rows=34 maximized=0",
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
        f"WOLFOS_DESKTOP_FILE_OPENED path=docs/readme.txt bytes={README} crc=ok",
        "WOLFOS_DESKTOP_FILES_CHANGED files=6 generation_advanced=1",
        "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_FOCUS window=8",
        "WOLFOS_DESKTOP_WINDOW app=8 state=open",
        f"WOLFOS_DESKTOP_EDITOR_SAVED path=notes/today.txt bytes={TODAY + 5}",
        "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_FOCUS window=7",
        "WOLFOS_DESKTOP_WINDOW app=8 state=closed",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_COMMAND name=mkdir",
        "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=cp",
        "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1",
        "WOLFOS_APP_SPAWN name=hello pid=1 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        HELLO,
        "WOLFOS_APP_SPAWN name=fault pid=2 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        FAULT,
        FAULT_EXIT,
        "WOLFOS_APP_SPAWN name=spin pid=3 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_APP_SPAWN name=count pid=4 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        COUNT,
        "WOLFOS_DESKTOP_COMMAND name=ps",
        "WOLFOS_APP_PRIORITY pid=3 priority=high",
        "WOLFOS_DESKTOP_COMMAND name=nice",
        "WOLFOS_DESKTOP_COMMAND name=kill",
        SPIN,
        "WOLFOS_DESKTOP_COMMAND name=install",
        "WOLFOS_DESKTOP_FILES_CHANGED files=6 generation_advanced=1",
        "WOLFOS_APP_FILE path=apps/hello.elf bytes=12560",
        "WOLFOS_APP_SPAWN name=hello pid=5 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        HELLO.replace("pid=1", "pid=5"),
        "WOLFOS_APP_SPAWN name=reader pid=6 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        CLOSED,
        READER,
        "WOLFOS_APP_SPAWN name=reader pid=7 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        NOTE_CLOSED,
        NOTE,
        "WOLFOS_APP_SPAWN name=note pid=8 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        SAVED,
        NOTE_EXIT,
        "WOLFOS_DESKTOP_FILES_CHANGED files=7 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=install",
        "WOLFOS_DESKTOP_FILES_CHANGED files=8 generation_advanced=1",
        PAINT_FILE,
        "WOLFOS_APP_SPAWN name=paint pid=9 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        PAINT_WINDOW,
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        PAINT_EXIT,
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        PAINT_FILE,
        "WOLFOS_APP_SPAWN name=paint pid=10 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        PAINT_WINDOW_2,
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_COMMAND name=kill",
        PAINT_CLOSED,
        PAINT_KILLED,
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_APP_SPAWN name=heap pid=11 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        HEAP_FREED,
        HEAP_EXIT,
        "WOLFOS_APP_SPAWN name=pingd pid=12 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_APP_SPAWN name=ping pid=13 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        PINGD_EXIT,
        PORTS_CLOSED,
        PING_EXIT,
        "WOLFOS_APP_SPAWN name=cinfo pid=14 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        STACKS[14], CINFO_EXIT,
        "WOLFOS_APP_SPAWN name=ls pid=15 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        STACKS[15], LS_EXIT,
        "WOLFOS_APP_SPAWN name=rinfo pid=16 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run",
        STACKS[16], RINFO_EXIT,
        "WOLFOS_DESKTOP_COMMAND name=install",
        "WOLFOS_DESKTOP_FILES_CHANGED files=9 generation_advanced=1",
        PLOT_FILE,
        "WOLFOS_APP_SPAWN name=plot pid=17 frames=9",
        "WOLFOS_DESKTOP_COMMAND name=run",
        PLOT_WINDOW,
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        STACKS[17], PLOT_EXIT,
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_APP_SPAWN name=board pid=18 frames=8",
        "WOLFOS_DESKTOP_COMMAND name=run",
        "WOLFOS_APP_SPAWN name=peek pid=19 frames=8",
        "WOLFOS_DESKTOP_COMMAND name=run",
        PEEK_HEAP,
        PEEK_EXIT,
        BOARD_HEAP,
        SHARED_FREED,
        BOARD_EXIT,
        "WOLFOS_APP_SPAWN name=cube pid=20 frames=11",
        "WOLFOS_DESKTOP_COMMAND name=run",
        CUBE_WINDOW,
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        STACKS[20], CUBE_EXIT,
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_APP_SPAWN name=gallery pid=21 frames=10",
        "WOLFOS_DESKTOP_COMMAND name=run",
        GALLERY_WINDOW,
        "WOLFOS_DESKTOP_FOCUS window=9",
        "WOLFOS_DESKTOP_WINDOW app=9 state=open",
        STACKS[21], GALLERY_EXIT,
        "WOLFOS_DESKTOP_FOCUS window=2",
        "WOLFOS_DESKTOP_WINDOW app=9 state=closed",
        "WOLFOS_DESKTOP_COMMAND name=poweroff",
    ]
    rows = with_placement(rows)
    rows.append(input_line)
    rows += tail if tail is not None else ["WOLFOS_ACPI_POWEROFF pm1a_before=0x0001 sci_en=1 os_enabled=1 pm1a_write=0x2001"]
    return "\r\n".join(rows) + "\r\n"


def image(width=800, height=600, paint=None):
    pixels = bytearray(bytes(BACKGROUND) * (width * height))

    def put(x, y, rgb):
        i = (y * width + x) * 3
        pixels[i:i + 3] = bytes(rgb)

    # The arrow at the dragged pointer: centre (400, 300) + DRAG.
    x, y = 400 + DRAG[0], 300 + DRAG[1]
    put(x, y, ARROW_OUTLINE)
    put(x + 1, y + 2, ARROW_FILL)
    # Independent sample fixture: each row spells the five expected glyphs.
    # The sixth pixel of every cell remains black.
    samples = (
        ("01110","10001","10001","10001","01010","01010","11011"),
        ("10101","10101","01110","00100","01110","10101","10101"),
        ("00000","00000","00000","01111","10001","01111","01001"),
        ("00000","00000","00000","11111","01010","01010","01010"),
        ("00111","01000","11110","01000","11110","01000","00111"),
    )
    for c, glyph in enumerate(samples):
        for row in range(10):
            bits = glyph[row] if row < len(glyph) else "00000"
            for col, bit in enumerate(bits + "0"):
                put(100 + DRAG[0] + c * 6 + col,
                    116 + DRAG[1] + 10 + row,
                    (170, 170, 170) if bit == "1" else (0, 0, 0))
    if paint:
        paint(put)
    return b"P6\n# WolfOS test\n%d %d\n255\n" % (width, height) + bytes(pixels)


class DesktopSessionEvidenceTests(unittest.TestCase):
    def test_the_desktop_boots_offline_with_or_without_an_adapter(self):
        validate(log(), SHUTDOWN, 0)
        none = log().replace("networks=1", "networks=0").replace("adapters=1", "adapters=0")
        validate(none, SHUTDOWN, 0, "none")
        for bad, adapters in ((none, "some"), (log(), "none"),
                              (log().replace("adapters=1", "adapters=2"), "some"),
                              (log().replace("drivers=0", "drivers=1"), "some"),
                              (log().replace("WOLFOS_NETWORK_OFFLINE adapters=1 drivers=0\r\n", ""), "some")):
            with self.assertRaises(ValueError):
                validate(bad, SHUTDOWN, 0, adapters)
        late = log().replace("WOLFOS_NETWORK_OFFLINE adapters=1 drivers=0\r\n", "").replace(
            "WOLFOS_BOOT_OK\r\n", "WOLFOS_BOOT_OK\r\nWOLFOS_NETWORK_OFFLINE adapters=1 drivers=0\r\n")
        with self.assertRaises(ValueError):
            validate(late, SHUTDOWN, 0)

    def test_realistic_success(self):
        summary = validate(log(), SHUTDOWN, 0)
        self.assertIn("terminal dragged to 60,100", summary)

    def test_a_long_motion_is_split_and_arrives_whole(self):
        for dx, dy in ((-848, 12), (1279, -799), (501, 0), (500, -500), (3, 0)):
            steps = strides(tuple(rel(dx, dy)), MOST_MOTION)
            moved = [[event["data"]["value"] for event in step] for step in steps]
            self.assertEqual([sum(axis) for axis in zip(*moved)], [dx, dy])
            self.assertTrue(all(abs(value) <= MOST_MOTION for step in moved for value in step))
            self.assertEqual([event["data"]["axis"] for event in steps[0]], ["x", "y"])

    def test_viewport_is_mandatory_unique_ordered_and_matches_ready(self):
        for replacement in ("", VIEWPORT_LINE + "\r\n" + VIEWPORT_LINE,
                            VIEWPORT_LINE.replace("logical=800x600", "logical=640x480"),
                            VIEWPORT_LINE.replace("physical=0,0", "physical=1,0"),
                            VIEWPORT_LINE.replace("800x600 pitch", "801x600 pitch"),
                            VIEWPORT_LINE.replace("pitch=3200", "pitch=3199"),
                            VIEWPORT_LINE.replace("framebuffer=800x600", "framebuffer=1024x768")):
            with self.assertRaises(ValueError):
                validate(log().replace(VIEWPORT_LINE, replacement), SHUTDOWN, 0)
        late = log().replace(VIEWPORT_LINE + "\r\n", "").replace(
            "WOLFOS_DESKTOP_COMMAND name=mem\r\n", "WOLFOS_DESKTOP_COMMAND name=mem\r\n" + VIEWPORT_LINE + "\r\n")
        with self.assertRaises(ValueError):
            validate(late, SHUTDOWN, 0)

    def test_the_free_memory_is_told_once_and_is_possible(self):
        for replacement in ("", MEMORY_LINE + "\r\n" + MEMORY_LINE, MEMORY_LINE + " extra=1",
                            MEMORY_LINE.replace("95115", "0"), MEMORY_LINE.replace("4091", "4096"),
                            MEMORY_LINE.replace("4091", "none")):
            with self.assertRaises(ValueError):
                validate(log().replace(MEMORY_LINE, replacement), SHUTDOWN, 0)

    def test_ready_line_is_parsed_and_strict(self):
        r = ready(log())
        self.assertEqual((r.width, r.height, r.x0, r.y0, r.tx, r.ty), (800, 600, 0, 0, 100, 116))
        for bad in (READY_LINE.replace("pointer=ps2-irq12", "pointer=none"),
                    READY_LINE.replace("layout=tr-q", "layout=us"),
                    READY_LINE.replace("focus=terminal", "focus=none"),
                    READY_LINE + " extra=1"):
            with self.assertRaises(ValueError):
                validate(log(ready_line=bad), SHUTDOWN, 0)

    def test_the_plan_clicks_the_bar_then_the_terminal(self):
        r = ready(log())
        self.assertEqual(plan(r), [("status", 0, STATUS_Y - 300), ("terminal", 0, 300 - STATUS_Y)])

    def test_every_event_is_required_in_order(self):
        events = [
            "WOLFOS_DESKTOP_COMMAND name=mem",
            "WOLFOS_DESKTOP_COMMAND name=cpu",
            "WOLFOS_DESKTOP_COMMAND name=help",
            "WOLFOS_DESKTOP_COMMAND name=help",
            "WOLFOS_DESKTOP_COMMAND name=pci",
            "WOLFOS_DESKTOP_COMMAND name=devices",
            "WOLFOS_DESKTOP_COMMAND name=clear",
            "WOLFOS_DESKTOP_COMMAND name=font",
            "WOLFOS_DESKTOP_FOCUS window=1",
            "WOLFOS_DESKTOP_FOCUS window=2",
            "WOLFOS_DESKTOP_MOVED window=2 x=60 y=100",
            "WOLFOS_DESKTOP_FOCUS window=3",
            "WOLFOS_DESKTOP_MOVED window=3 x=467 y=392",
            "WOLFOS_DESKTOP_FOCUS window=2",
            "WOLFOS_DESKTOP_FOCUS window=4",
            "WOLFOS_DESKTOP_WINDOW app=4 state=open",
            "WOLFOS_DESKTOP_LAYOUT name=us",
            "WOLFOS_DESKTOP_POINTER_SPEED value=2",
            "WOLFOS_DESKTOP_POINTER_SPEED value=1",
            "WOLFOS_DESKTOP_FOCUS window=2",
            "WOLFOS_DESKTOP_WINDOW app=4 state=closed",
            "WOLFOS_DESKTOP_FOCUS window=3",
            "WOLFOS_DESKTOP_FOCUS window=2",
            "WOLFOS_DESKTOP_WINDOW app=3 state=minimized",
            "WOLFOS_DESKTOP_FOCUS window=3",
            "WOLFOS_DESKTOP_WINDOW app=3 state=open",
            "WOLFOS_DESKTOP_FOCUS window=2",
            "WOLFOS_DESKTOP_COMMAND name=poweroff",
        ]
        for n in range(len(events)):
            with self.assertRaises(ValueError):
                validate(log(events=events[:n] + events[n + 1:]), SHUTDOWN, 0)
        with self.assertRaises(ValueError):
            validate(log(events=[events[1], events[0]] + events[2:]), SHUTDOWN, 0)
        for unexpected in ("WOLFOS_DESKTOP_COMMAND name=help", "WOLFOS_DESKTOP_COMMAND name=unknown"):
            with self.assertRaises(ValueError):
                validate(log(events=events[:2] + [unexpected] + events[2:]), SHUTDOWN, 0)
        moved_elsewhere = events[:9] + ["WOLFOS_DESKTOP_MOVED window=2 x=61 y=100"] + events[10:]
        with self.assertRaises(ValueError):
            validate(log(events=moved_elsewhere), SHUTDOWN, 0)

    def test_failure_lines_fail(self):
        for flag in ("WOLFOS_PANIC: boom", "WOLFOS_DESKTOP_INPUT_LOST device=mouse",
                     "WOLFOS_DESKTOP_ERROR stage=key reason=screen",
                     "WOLFOS_DESKTOP_POWEROFF_FAIL reason=no_fadt",
                     "WOLFOS_DESKTOP_POINTER_UNAVAILABLE reason=no_mouse_reply"):
            with self.assertRaises(ValueError):
                validate(log(tail=[flag]), SHUTDOWN, 0)

    def test_input_counts_must_balance(self):
        for old, new in (("keyboard_eois=92", "keyboard_eois=91"),
                         ("keyboard_irqs=92 keyboard_eois=92", "keyboard_irqs=20 keyboard_eois=20"),
                         ("keyboard_dropped=0", "keyboard_dropped=1"),
                         ("mouse_eois=33", "mouse_eois=32"),
                         ("mouse_irqs=33 mouse_eois=33", "mouse_irqs=12 mouse_eois=12"),
                         ("mouse_lost=0", "mouse_lost=1"),
                         ("mouse_resync=0", "mouse_resync=2"),
                         ("mouse_overflow=0", "mouse_overflow=1")):
            with self.assertRaises(ValueError, msg=new):
                validate(log(input_line=INPUT_LINE.replace(old, new)), SHUTDOWN, 0)

    def test_qemu_must_stop_by_guest_shutdown(self):
        with self.assertRaises(ValueError):
            validate(log(), [], 0)
        with self.assertRaises(ValueError):
            validate(log(), [{"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-reset"}}], 0)
        with self.assertRaises(ValueError):
            validate(log(), SHUTDOWN + [{"event": "RESET"}], 0)
        with self.assertRaises(ValueError):
            validate(log(), SHUTDOWN, 1)
        with self.assertRaises(ValueError):
            validate(log(tail=[]), SHUTDOWN, 0)

    def test_screendump_checks(self):
        r = ready(log())
        bar = taskbar_colour(TASKBAR_SOURCE.read_text())
        self.assertEqual(bar, (0x10, 0x14, 0x1C))

        def with_bar(paint=None, **size):
            def both(put):
                put(0, 599, bar)
                if paint:
                    paint(put)
            return image(paint=both, **size)

        self.assertIn("arrow at 360,284", check_screen(with_bar(), r, bar))
        no_arrow = with_bar(paint=lambda put: put(360, 284, BACKGROUND))
        with self.assertRaises(ValueError):
            check_screen(no_arrow, r, bar)
        corner = with_bar(paint=lambda put: put(100 + 599, 116 + 399, (0, 0, 0)))
        with self.assertRaises(ValueError):
            check_screen(corner, r, bar)
        with self.assertRaisesRegex(ValueError, "screendump size"):
            check_screen(with_bar(width=1024, height=768), r, bar)
        with self.assertRaises(ValueError):
            check_screen(with_bar(width=640, height=480), r, bar)
        bad_font = with_bar(paint=lambda put: put(100 + DRAG[0] + 1,
                                                  116 + DRAG[1] + 10,
                                                  (0, 0, 0)))
        with self.assertRaisesRegex(ValueError, "Unicode sample pixel mismatch"):
            check_screen(bad_font, r, bar)
        # No taskbar at the bottom edge, or the background missing above it.
        with self.assertRaisesRegex(ValueError, "no taskbar"):
            check_screen(image(), r, bar)
        above = with_bar(paint=lambda put: put(0, 599 - 20, bar))
        with self.assertRaisesRegex(ValueError, "above the taskbar"):
            check_screen(above, r, bar)
        with self.assertRaisesRegex(ValueError, "exactly once"):
            taskbar_colour("pub const BAR: u32 = 0xff00_0000;\npub const BAR: u32 = 0xff00_0001;\n")

    def test_ppm_parsing(self):
        width, height, pixels = ppm(b"P6 2 1 255\n" + bytes(6))
        self.assertEqual((width, height, len(pixels)), (2, 1, 6))
        with self.assertRaises(ValueError):
            ppm(b"P6 2 1 65535\n" + bytes(12))
        with self.assertRaises(ValueError):
            ppm(b"P6 2 1 255\n" + bytes(5))


class WindowFrameEvidenceTests(unittest.TestCase):
    COLOURS = frame_colours(FRAME_SOURCE.read_text())

    def frames(self, width=800, height=600, paint=None):
        r = ready(log())
        pixels = bytearray(bytes(BACKGROUND) * (width * height))

        def put(x, y, rgb):
            i = (y * width + x) * 3
            pixels[i:i + 3] = bytes(rgb)

        put(587 + MONITOR_DRAG[0] - 1 + 2, 52 + MONITOR_DRAG[1] - 16 + 2, self.COLOURS["ACTIVE"])
        put(100 + DRAG[0] - 1 + 2, 116 + DRAG[1] - 16 + 2, self.COLOURS["INACTIVE"])
        if paint:
            paint(put)
        return r, b"P6\n%d %d\n255\n" % (width, height) + bytes(pixels)

    def test_colours_come_from_the_rust_source(self):
        self.assertEqual(self.COLOURS, {"ACTIVE": (0x2F, 0x6D, 0xB5), "INACTIVE": (0x3A, 0x3F, 0x4A)})
        with self.assertRaises(ValueError):
            frame_colours("const ACTIVE: Colours = nothing;")

    def test_the_monitor_title_is_clear_of_the_terminal(self):
        r = ready(log())
        self.assertEqual(monitor_title(r), (736, 44))
        crowded = READY_LINE.replace("monitor=587,52", "monitor=450,52")
        with self.assertRaises(ValueError):
            monitor_title(ready(log(ready_line=crowded)))

    def test_frames_on_screen(self):
        r, shot = self.frames()
        self.assertIn("WolfMonitor moved", check_frames(shot, r, self.COLOURS))
        # The monitor's bar not active, or the terminal's active, fails.
        mx, my = 587 + MONITOR_DRAG[0] + 1, 52 + MONITOR_DRAG[1] - 14
        r, shot = self.frames(paint=lambda put: put(mx, my, self.COLOURS["INACTIVE"]))
        with self.assertRaises(ValueError):
            check_frames(shot, r, self.COLOURS)
        tx, ty = 100 + DRAG[0] + 1, 116 + DRAG[1] - 14
        r, shot = self.frames(paint=lambda put: put(tx, ty, self.COLOURS["ACTIVE"]))
        with self.assertRaises(ValueError):
            check_frames(shot, r, self.COLOURS)
        # Something left where the monitor's bar was fails.
        r, shot = self.frames(paint=lambda put: put(587 + 40, 52 - 14, self.COLOURS["INACTIVE"]))
        with self.assertRaises(ValueError):
            check_frames(shot, r, self.COLOURS)


class TaskbarEvidenceTests(unittest.TestCase):
    COLOURS = frame_colours(FRAME_SOURCE.read_text())
    FOCUSED = focused_button_colour(TASKBAR_SOURCE.read_text())

    def shot(self, paint=None, width=800, height=600):
        pixels = bytearray(bytes(BACKGROUND) * (width * height))

        def put(x, y, rgb):
            i = (y * width + x) * 3
            pixels[i:i + 3] = bytes(rgb)

        put(320 - 1 + 2, 185 - 16 + 2, self.COLOURS["ACTIVE"])
        put(256 + 88, 590, self.FOCUSED)
        if paint:
            paint(put)
        return b"P6\n%d %d\n255\n" % (width, height) + bytes(pixels)

    def test_geometry_and_colours(self):
        r = ready(log())
        self.assertEqual((r.sx, r.sy), (320, 185))
        self.assertEqual(taskbar_point(r, 0), (24, 590))
        self.assertEqual(taskbar_point(r, 2), (256, 590))
        self.assertEqual(self.FOCUSED, (0x2F, 0x6D, 0xB5))
        with self.assertRaises(ValueError):
            focused_button_colour("nothing here")

    def test_settings_on_screen(self):
        r = ready(log())
        self.assertIn("WolfSettings launched", check_settings(self.shot(), r, self.COLOURS, self.FOCUSED))
        bad_frame = self.shot(lambda put: put(320 + 1, 185 - 14, self.COLOURS["INACTIVE"]))
        with self.assertRaises(ValueError):
            check_settings(bad_frame, r, self.COLOURS, self.FOCUSED)
        bad_button = self.shot(lambda put: put(256 + 88, 590, BACKGROUND))
        with self.assertRaises(ValueError):
            check_settings(bad_button, r, self.COLOURS, self.FOCUSED)

    def test_lifecycle_events_are_required(self):
        for line in ("WOLFOS_DESKTOP_WINDOW app=4 state=closed", "WOLFOS_DESKTOP_LAYOUT name=us",
                     "WOLFOS_DESKTOP_WINDOW app=3 state=minimized",
                     "WOLFOS_DESKTOP_RESIZE window=2 cols=133 rows=52 maximized=1",
                     "WOLFOS_DESKTOP_MOVED window=2 x=1 y=48",
                     "WOLFOS_DESKTOP_RESIZE window=2 cols=80 rows=34 maximized=0"):
            text = log().replace(line + "\r\n", "", 1)
            with self.assertRaises(ValueError, msg=line):
                validate(text, SHUTDOWN, 0)

    def test_resize_events_must_match_the_grid(self):
        for good, bad in (("cols=133 rows=52 maximized=1", "cols=133 rows=52 maximized=0"),
                          ("cols=80 rows=34", "cols=81 rows=34"),
                          ("x=1 y=48", "x=0 y=48")):
            with self.assertRaises(ValueError, msg=bad):
                validate(log().replace(good, bad, 1), SHUTDOWN, 0)

    def test_maximized_grid_follows_the_desktop(self):
        r = ready(log())
        self.assertEqual(maximized_grid(r), (133, 52))
        small = ready(log(ready_line=READY_LINE.replace("width=800 height=600", "width=640 height=480")))
        self.assertEqual(maximized_grid(small), (106, 40))

    def test_maximized_on_screen(self):
        r = ready(log())
        colours = frame_colours(FRAME_SOURCE.read_text())
        bar = taskbar_colour(TASKBAR_SOURCE.read_text())
        corner = (1 + 133 * CELL[0] - 1, BELOW_STATUS + 16 + 52 * CELL[1] - 1)

        def shot(title=True, content=True, below=False, taskbar=True):
            def paint(put):
                if title:
                    put(2, BELOW_STATUS + 2, colours["ACTIVE"])
                if content:
                    put(*corner, TERMINAL_BG)
                if below:
                    put(corner[0], corner[1] + GRIP + 1, TERMINAL_BG)
                if taskbar:
                    put(0, 599, bar)
            return image(paint=paint)

        self.assertIn("maximised to 133x52", check_maximized(shot(), r, colours, bar))
        for broken, reason in ((shot(title=False), "title bar"), (shot(content=False), "does not reach"),
                               (shot(below=True), "past its grip"), (shot(taskbar=False), "taskbar")):
            with self.assertRaisesRegex(ValueError, reason):
                check_maximized(broken, r, colours, bar)

    def test_launcher_events_are_required(self):
        text = log()
        for line in ("WOLFOS_DESKTOP_LAUNCHER state=open", "WOLFOS_DESKTOP_LAUNCHER state=closed"):
            with self.assertRaises(ValueError, msg=line):
                validate(text.replace(line + "\r\n", "", 1), SHUTDOWN, 0)
        # Launched from the menu: the window opens after the menu closes.
        swapped = text.replace("WOLFOS_DESKTOP_LAUNCHER state=closed\r\nWOLFOS_DESKTOP_WINDOW app=4 state=open",
                               "WOLFOS_DESKTOP_WINDOW app=4 state=open\r\nWOLFOS_DESKTOP_LAUNCHER state=closed", 1)
        self.assertNotEqual(swapped, text)
        with self.assertRaises(ValueError):
            validate(swapped, SHUTDOWN, 0)

    def test_launcher_geometry(self):
        r = ready(log())
        self.assertEqual(start_point(r), (800 - 4 - 52 + 10, 590))
        # Heading, then WolfTerminal, WolfMonitor, WolfSettings, WolfFiles,
        # WolfEditor, Sign out, Restart and Power off.
        self.assertEqual(launcher_entries(LAUNCHER_SOURCE.read_text()), 8)
        self.assertEqual(launcher_corner(r), (800 - 4 - 4 - 132, 600 - 20 - 4 - 90))
        with self.assertRaisesRegex(ValueError, "exactly once"):
            launcher_entries("")

    def test_launcher_on_screen(self):
        r = ready(log())
        lit = focused_button_colour(TASKBAR_SOURCE.read_text())
        lx, ly = launcher_corner(r)
        sel = (lx + 132 - 3, ly + 15)
        button = (800 - 4 - 52 + 2, 590)

        def shot(selected=True, heading=False, second=False, button_lit=True):
            def paint(put):
                if selected:
                    put(*sel, SELECTED)
                if heading:
                    put(sel[0], sel[1] - 10, SELECTED)
                if second:
                    put(sel[0], sel[1] + 10, SELECTED)
                if button_lit:
                    put(*button, lit)
            return image(paint=paint)

        self.assertIn("launcher open", check_launcher(shot(), r, lit))
        for broken, reason in ((shot(selected=False), "no selected"), (shot(heading=True), "heading"),
                               (shot(second=True), "more than one"), (shot(button_lit=False), "not lit")):
            with self.assertRaisesRegex(ValueError, reason):
                check_launcher(broken, r, lit)

    def test_the_wolffs_volume_line_is_required_before_ready(self):
        self.assertIn("poweroff", validate(log(), SHUTDOWN, 0))
        for bad in (None, FILES_LINE.replace("files=4", "files=3"), FILES_LINE.replace("generation=8", "generation=1"),
                    FILES_LINE.replace("storage=ram", "storage=disk"), FILES_LINE.replace("free_kib=4092", "free_kib=0"), FILES_LINE.replace("free_kib=4092", "free_kib=240"),
                    "WOLFOS_DESKTOP_FILES volume=none reason=geometry"):
            with self.assertRaises(ValueError, msg=bad):
                validate(log(files_line=bad), SHUTDOWN, 0)
        # Twice, or after READY, is refused too.
        twice = log().replace(FILES_LINE, FILES_LINE + "\r\n" + FILES_LINE, 1)
        with self.assertRaises(ValueError):
            validate(twice, SHUTDOWN, 0)
        rows = log().split("\r\n")
        ready_at = next(i for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_READY"))
        with self.assertRaises(ValueError):
            check_files_line(rows, ready_at - 2)

    def test_the_file_read_must_match_the_seeded_size(self):
        self.assertGreater(README, 100)
        for good, bad in ((f"bytes={README} ", f"bytes={README + 1} "), ("path=docs/readme.txt", "path=docs/keys.txt")):
            with self.assertRaises(ValueError, msg=bad):
                validate(log().replace(good, bad, 1), SHUTDOWN, 0)
        with self.assertRaisesRegex(ValueError, "exactly once"):
            seeded_size("", "docs/readme.txt")

    def test_the_delete_must_commit(self):
        delete = "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1"
        for bad in (delete.replace("advanced=1", "advanced=0"), delete.replace("files=4", "files=5")):
            text = log().replace(delete, bad, 1)
            with self.assertRaises(ValueError, msg=bad):
                validate(text, SHUTDOWN, 0)

    def test_every_settings_change_must_be_written(self):
        saved = "WOLFOS_DESKTOP_SETTINGS_SAVED file=settings.conf layout=us speed=2"
        written = "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1"
        for good, bad in ((saved, saved.replace("speed=2", "speed=1")), (saved, saved.replace("layout=us", "layout=tr-q")),
                          (saved + "\r\n", ""), (written + "\r\n", ""), (written, written.replace("files=5", "files=4"))):
            with self.assertRaises(ValueError, msg=bad):
                validate(log().replace(good, bad, 1), SHUTDOWN, 0)


    def test_the_editor_save_must_match_what_was_typed(self):
        self.assertEqual(len(EDITED), 5)
        good = f"WOLFOS_DESKTOP_EDITOR_SAVED path=notes/today.txt bytes={TODAY + 5}"
        for bad in (good.replace(f"bytes={TODAY + 5}", f"bytes={TODAY}"),
                    good.replace("notes/today.txt", "untitled.txt"), None):
            text = log()
            text = text.replace(good + "\r\n", "" if bad is None else bad + "\r\n", 1)
            with self.assertRaises(ValueError, msg=bad):
                validate(text, SHUTDOWN, 0)
        # The save's own WolfFS transaction is required too.
        text = log().replace("bytes={}\r\nWOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1".format(TODAY + 5),
                             "bytes={}".format(TODAY + 5), 1)
        with self.assertRaises(ValueError):
            validate(text, SHUTDOWN, 0)



class RingThreeAppEvidenceTests(unittest.TestCase):
    def rows(self, **change):
        rows = {"HELLO": HELLO, "FAULT": FAULT, "FAULT_EXIT": FAULT_EXIT, "COUNT": COUNT, "SPIN": SPIN,
                "READER": READER, "CLOSED": CLOSED, "NOTE": NOTE, "NOTE_CLOSED": NOTE_CLOSED,
                "SAVED": SAVED, "NOTE_EXIT": NOTE_EXIT, "PRIORITY": PRIORITY, "PAINT_FILE": PAINT_FILE,
                "PAINT_WINDOW": PAINT_WINDOW, "PAINT_EXIT": PAINT_EXIT, "PAINT_WINDOW_2": PAINT_WINDOW_2,
                "PAINT_CLOSED": PAINT_CLOSED, "PAINT_KILLED": PAINT_KILLED, "HEAP_FREED": HEAP_FREED,
                "HEAP_EXIT": HEAP_EXIT, "PINGD_EXIT": PINGD_EXIT, "PORTS_CLOSED": PORTS_CLOSED,
                "PING_EXIT": PING_EXIT, "CINFO_EXIT": CINFO_EXIT, "LS_EXIT": LS_EXIT, "RINFO_EXIT": RINFO_EXIT,
                "PLOT_FILE": PLOT_FILE, "PLOT_WINDOW": PLOT_WINDOW, "PLOT_EXIT": PLOT_EXIT,
                "PEEK_HEAP": PEEK_HEAP, "PEEK_EXIT": PEEK_EXIT, "BOARD_HEAP": BOARD_HEAP,
                "SHARED_FREED": SHARED_FREED, "BOARD_EXIT": BOARD_EXIT, "CUBE_WINDOW": CUBE_WINDOW,
                "CUBE_EXIT": CUBE_EXIT, "GALLERY_WINDOW": GALLERY_WINDOW, "GALLERY_EXIT": GALLERY_EXIT}
        for key, (old, new) in change.items():
            rows[key] = rows[key].replace(old, new)
        return SPAWNS + [FILE, rows["PRIORITY"], rows["HELLO"], rows["FAULT"], rows["FAULT_EXIT"], rows["COUNT"], rows["SPIN"],
                         HELLO.replace("pid=1", "pid=5"), rows["CLOSED"], rows["READER"], rows["NOTE_CLOSED"],
                         rows["NOTE"], rows["SAVED"], rows["NOTE_EXIT"], rows["PAINT_FILE"], rows["PAINT_WINDOW"],
                         rows["PAINT_EXIT"], PAINT_FILE, rows["PAINT_WINDOW_2"], rows["PAINT_CLOSED"], rows["PAINT_KILLED"],
                         rows["HEAP_FREED"], rows["HEAP_EXIT"], rows["PINGD_EXIT"], rows["PORTS_CLOSED"],
                         rows["PING_EXIT"], STACKS[14], rows["CINFO_EXIT"], STACKS[15], rows["LS_EXIT"], STACKS[16], rows["RINFO_EXIT"],
                         rows["PLOT_FILE"], rows["PLOT_WINDOW"], STACKS[17], rows["PLOT_EXIT"], rows["PEEK_HEAP"],
                         rows["PEEK_EXIT"], rows["BOARD_HEAP"], rows["SHARED_FREED"], rows["BOARD_EXIT"],
                         rows["CUBE_WINDOW"], STACKS[20], rows["CUBE_EXIT"], rows["GALLERY_WINDOW"], STACKS[21], rows["GALLERY_EXIT"]]

    def test_every_run_is_required_as_logged(self):
        self.assertIn("spin killed after 41 ticks", check_apps(self.rows(), README, TODAY + 5))
        full = self.rows()
        for n in range(len(full)):
            with self.assertRaises(ValueError, msg=full[n]):
                check_apps(full[:n] + full[n + 1:], README, TODAY + 5)
        with self.assertRaises(ValueError):
            check_apps(SPAWNS + [FILE, PRIORITY, HELLO, FAULT_EXIT, FAULT, COUNT, SPIN, HELLO.replace("pid=1", "pid=5"),
                                 CLOSED, READER, NOTE_CLOSED, NOTE, SAVED, NOTE_EXIT, PAINT_FILE, PAINT_WINDOW,
                                 PAINT_EXIT, PAINT_FILE, PAINT_WINDOW_2, PAINT_CLOSED, PAINT_KILLED, HEAP_FREED,
                                 HEAP_EXIT, PINGD_EXIT, PORTS_CLOSED, PING_EXIT, CINFO_EXIT, LS_EXIT, RINFO_EXIT,
                                 PLOT_FILE, PLOT_WINDOW, PLOT_EXIT, PEEK_HEAP, PEEK_EXIT, BOARD_HEAP, SHARED_FREED,
                                 BOARD_EXIT, CUBE_WINDOW, CUBE_EXIT, GALLERY_WINDOW, GALLERY_EXIT], README, TODAY + 5)
        for bad in (FILE.replace("bytes=12560", "bytes=0"), FILE.replace("apps/hello.elf", "hello.elf")):
            rows = self.rows()
            rows[rows.index(FILE)] = bad
            with self.assertRaises(ValueError):
                check_apps(rows, README, TODAY + 5)

    def test_shared_and_heap_frames_go_back_in_order(self):
        rows = self.rows()
        rows.remove(SHARED_FREED)
        rows.insert(rows.index(PEEK_EXIT), SHARED_FREED)
        with self.assertRaises(ValueError):
            check_apps(rows, README, TODAY + 5)
        # A C runtime's mapped pages go back at its end, never after or not
        # at all, and never less than its stack.
        for place, row in ((0, "frames=40"), (1, "frames=18"), (0, None), (0, "frames=17")):
            rows = self.rows()
            rows.remove(STACKS[14])
            if row:
                rows.insert(rows.index(CINFO_EXIT) + place, f"WOLFOS_APP_HEAP_FREED pid=14 {row}")
            if row == "frames=40":
                self.assertIn("read-only", check_apps(rows, README, TODAY + 5))
                continue
            with self.assertRaises(ValueError, msg=(place, row)):
                check_apps(rows, README, TODAY + 5)
        rows = self.rows()
        rows.insert(rows.index(HEAP_EXIT), "WOLFOS_APP_HEAP_FREED pid=12 frames=1")
        with self.assertRaises(ValueError):
            check_apps(rows, README, TODAY + 5)

    def test_wrong_counts_leaks_or_kernel_faults_fail(self):
        for key, old, new in (
            ("HELLO", "exit=0", "exit=1"), ("HELLO", "syscalls=35", "syscalls=34"),
            ("HELLO", "frames_freed=7", "frames_freed=6"), ("HELLO", "pmm_no_leak=1", "pmm_no_leak=0"),
            ("HELLO", "cpl3=1", "cpl3=0"), ("HELLO", "preemptive=1", "preemptive=0"),
            ("FAULT_EXIT", "exit=-1", "exit=0"), ("FAULT", "vector=14", "vector=13"),
            ("FAULT", "error=0x4", "error=0x0"), ("FAULT", "error=0x4", "error=0x6"),
            ("FAULT", "rip=0x8000401026", "rip=0xffff800000001000"),
            ("COUNT", "exit=0", "exit=1"), ("COUNT", "syscalls=47", "syscalls=46"),
            ("SPIN", "exit=-9", "exit=0"), ("SPIN", "ticks=41", "ticks=0"), ("SPIN", "syscalls=0", "syscalls=1"),
            ("READER", "exit=0", "exit=5"), ("READER", f"syscalls={READER_CALLS}", f"syscalls={READER_CALLS - 1}"),
            ("CLOSED", "files=1", "files=0"), ("CLOSED", "pid=6", "pid=5"),
            ("NOTE", f"syscalls={NOTE_CALLS}", f"syscalls={NOTE_CALLS + 1}"), ("NOTE_CLOSED", "pid=7", "pid=6"),
            ("SAVED", "bytes=11", "bytes=10"), ("SAVED", "data/note/", "docs/"), ("NOTE_EXIT", "exit=0", "exit=5"),
            ("NOTE_EXIT", "syscalls=23", "syscalls=22"), ("PRIORITY", "pid=3", "pid=4"),
            ("PRIORITY", "priority=high", "priority=low"),
            ("PAINT_EXIT", "exit=0", "exit=4"), ("PAINT_EXIT", "syscalls=28", "syscalls=27"),
            ("PAINT_KILLED", "exit=-9", "exit=0"), ("PAINT_KILLED", "syscalls=4", "syscalls=0"),
            ("PAINT_WINDOW", "width=240", "width=200"), ("PAINT_WINDOW_2", "handle=0x201", "handle=0x101"),
            ("PAINT_CLOSED", "windows=1", "windows=0"), ("PAINT_FILE", "apps/paint.elf", "apps/hello.elf"),
            ("HEAP_FREED", "frames=24675", "frames=24674"), ("HEAP_EXIT", "exit=0", "exit=5"),
            ("HEAP_EXIT", "syscalls=29", "syscalls=28"),
            ("PINGD_EXIT", "exit=0", "exit=2"), ("PINGD_EXIT", "syscalls=5", "syscalls=4"),
            ("PING_EXIT", "exit=0", "exit=4"), ("PING_EXIT", "syscalls=10", "syscalls=9"),
            ("PORTS_CLOSED", "ports=1", "ports=0"), ("PORTS_CLOSED", "pid=13", "pid=12"),
            ("CINFO_EXIT", "exit=0", "exit=7"), ("CINFO_EXIT", "syscalls=120", "syscalls=43"),
            ("LS_EXIT", "exit=0", "exit=1"), ("RINFO_EXIT", "exit=0", "exit=6"),
            ("PLOT_EXIT", "exit=0", "exit=3"), ("PLOT_EXIT", "frames_freed=9", "frames_freed=8"),
            ("PLOT_FILE", "apps/plot.elf", "apps/hello.elf"),
            ("PEEK_EXIT", "exit=0", "exit=5"), ("BOARD_EXIT", "exit=0", "exit=1"),
            ("SHARED_FREED", "frames=1", "frames=2"), ("PEEK_HEAP", "frames=18", "frames=19"),
            ("CUBE_EXIT", "exit=0", "exit=4"), ("CUBE_WINDOW", "height=208", "height=200"), ("PLOT_WINDOW", "width=320", "width=32"),
        ):
            with self.assertRaises(ValueError, msg=new):
                check_apps(self.rows(**{key: (old, new)}), README, TODAY + 5)

    def test_a_refusal_or_a_wrong_spawn_fails(self):
        with self.assertRaises(ValueError):
            check_apps(self.rows() + ["WOLFOS_APP_REFUSED name=hello reason=Memory"], README, TODAY + 5)
        with self.assertRaises(ValueError):
            check_apps([SPAWNS[0], SPAWNS[1], SPAWNS[3], SPAWNS[2]] + SPAWNS[4:]
                       + self.rows()[len(SPAWNS):],
                       README, TODAY + 5)

    def test_the_process_commands_are_required(self):
        rows = log().split("\r\n")
        for name in ("run", "ps", "nice", "kill", "install"):
            at = [i for i, row in enumerate(rows) if row == f"WOLFOS_DESKTOP_COMMAND name={name}"]
            self.assertTrue(at)
            without = "\r\n".join(row for i, row in enumerate(rows) if i != at[0])
            with self.assertRaises(ValueError):
                validate(without, SHUTDOWN, 0)
    def test_a_killed_paints_window_is_closed_before_its_exit(self):
        rows = self.rows()
        at = rows.index(PAINT_CLOSED)
        rows[at], rows[at + 1] = rows[at + 1], rows[at]
        with self.assertRaises(ValueError):
            check_apps(rows, README, TODAY + 5)
        # A window left open after paint exited by itself is also wrong.
        with self.assertRaises(ValueError):
            check_apps(self.rows() + ["WOLFOS_APP_WINDOWS_CLOSED pid=9 windows=1"], README, TODAY + 5)


class PaintScreenEvidenceTests(unittest.TestCase):
    def shot(self, box=144, strip=240 * 22):
        r = ready(log())
        width, height = 800, 600
        pixels = bytearray(bytes(BACKGROUND) * (width * height))
        for n, colour in enumerate([PAINT_BLUE] * box + [PAINT_STRIP] * strip):
            pixels[n * 3:n * 3 + 3] = bytes(colour)
        return b"P6\n%d %d\n255\n" % (width, height) + bytes(pixels), r

    def test_paints_box_and_title_strip_must_show(self):
        image, r = self.shot()
        self.assertIn("144 box pixels", check_paint_screen(image, r))
        for box, strip in ((0, 240 * 22), (99, 240 * 22), (145, 240 * 22), (144, 100)):
            image, r = self.shot(box, strip)
            with self.assertRaises(ValueError, msg=(box, strip)):
                check_paint_screen(image, r)


class CubeScreenEvidenceTests(unittest.TestCase):
    def shot(self, faces, background=240 * 200):
        r = ready(log())
        width, height = 800, 600
        pixels = bytearray(bytes(BACKGROUND) * (width * height))
        lit = {light: colour for colour, light in cube_colours().items()}
        colours = [CUBE_BACKGROUND] * background
        for light, n in faces.items():
            colours += [lit[light]] * n
        for n, colour in enumerate(colours):
            pixels[n * 3:n * 3 + 3] = bytes(colour)
        return b"P6\n%d %d\n255\n" % (width, height) + bytes(pixels), r

    def test_lit_faces_at_two_brightnesses_must_show(self):
        image, r = self.shot({0xFF: 900, 0xD0: 400})
        self.assertIn("at 2 brightnesses (1300 pixels)", check_cube_screen(image, r))
        for faces, background in (({0xFF: 1300}, 240 * 200), ({0xFF: 500, 0xD0: 200}, 240 * 200),
                                  ({0xFF: 900, 0xD0: 400}, 100), ({}, 240 * 200)):
            image, r = self.shot(faces, background)
            with self.assertRaises(ValueError, msg=(faces, background)):
                check_cube_screen(image, r)


class GalleryScreenEvidenceTests(unittest.TestCase):
    def shot(self, disc, ring, background=240 * 160):
        r = ready(log())
        width, height = 800, 600
        pixels = bytearray(bytes(BACKGROUND) * (width * height))
        colours = [GALLERY_DISC] * disc + [GALLERY_RING] * ring + [GALLERY_BACKGROUND] * background
        for n, colour in enumerate(colours):
            pixels[n * 3:n * 3 + 3] = bytes(colour)
        return b"P6\n%d %d\n255\n" % (width, height) + bytes(pixels), r

    def test_three_discs_from_the_image_must_show_over_the_background(self):
        image, r = self.shot(3 * 380, 3 * 230)
        self.assertIn("three discs from one image (1140 disc, 690 ring pixels)", check_gallery_screen(image, r))
        # One or two discs, a fourth, no rings, or no background are wrong.
        for disc, ring, background in ((380, 230, 240 * 160), (2 * 380, 2 * 230, 240 * 160),
                                       (4 * 380, 4 * 230, 240 * 160), (3 * 380, 0, 240 * 160),
                                       (3 * 380, 3 * 230, 100)):
            image, r = self.shot(disc, ring, background)
            with self.assertRaises(ValueError, msg=(disc, ring, background)):
                check_gallery_screen(image, r)


class SmpPlacementTests(unittest.TestCase):
    """ADR-0360, ADR-0361: every program runs at CPL3 on the AP, one moves
    to the BSP and back, and a program that ran on both is retired only
    after both acknowledged its TLB round."""

    def rows(self):
        return [row.rstrip("\r") for row in log().splitlines()]

    def test_every_program_runs_on_the_ap_and_count_moves(self):
        summary = check_smp(self.rows())
        self.assertEqual(summary, "all 21 programs ran on AP 1, 1 moved between CPUs, 1 ran on both and each "
                                  "CPU acknowledged its TLB round, spin in 5 preempted slices")
        self.assertIn(summary, validate(log(), SHUTDOWN, 0))

    def test_the_ap_must_be_prepared_and_online_before_programs(self):
        rows = self.rows()
        for bad in ([r for r in rows if r != SMP_PREPARED],
                    [r for r in rows if r != SMP_ONLINE],
                    rows + [SMP_PREPARED],
                    rows + ["WOLFOS_SMP_DESKTOP_AP cpu=1 online=0"],
                    [r.replace("aps=1", "aps=0") for r in rows],
                    [r.replace("ok=1", "ok=0") for r in rows]):
            with self.assertRaises(ValueError):
                check_smp(bad)
        late = [r for r in rows if r != SMP_ONLINE]
        late.insert(late.index("WOLFOS_APP_SPAWN name=fault pid=2 frames=7"), SMP_ONLINE)
        with self.assertRaises(ValueError):
            check_smp(late)

    def test_each_exit_needs_its_placement(self):
        rows = self.rows()
        cpu_rows = [i for i, r in enumerate(rows) if r.startswith("WOLFOS_APP_CPU ")]
        self.assertEqual(len(cpu_rows), 21)
        for i in cpu_rows:
            with self.assertRaises(ValueError, msg=rows[i]):
                check_smp(rows[:i] + rows[i + 1:])
            for wrong in (re.sub(r"cpu=\d", "cpu=2", rows[i]), re.sub(r"ran=0x\d", "ran=0x1", rows[i]),
                          re.sub(r"slices=\d+", "slices=0", rows[i]), re.sub(r"migrations=\d+", "migrations=2", rows[i]),
                          rows[i].replace(" pid=", " pid=9"), rows[i].replace("ran=0x", "ran=0x1")):
                changed = list(rows)
                changed[i] = wrong
                with self.assertRaises(ValueError, msg=wrong):
                    check_smp(changed)
        # A placement after its exit fails.
        swapped = list(rows)
        first = cpu_rows[0]
        swapped[first], swapped[first + 1] = swapped[first + 1], swapped[first]
        with self.assertRaises(ValueError):
            check_smp(swapped)

    def test_a_program_on_two_cpus_needs_both_acknowledgements(self):
        rows = self.rows()
        for wrong in (COUNT_ROUND.replace("acked=0x3", "acked=0x2"), COUNT_ROUND.replace("targets=0x3", "targets=0x2"),
                      COUNT_ROUND.replace("pid=4", "pid=3")):
            changed = [wrong if r == COUNT_ROUND else r for r in rows]
            with self.assertRaises(ValueError, msg=wrong):
                check_smp(changed)
        with self.assertRaises(ValueError):
            check_smp([r for r in rows if r != COUNT_ROUND])
        # A program that ran on one CPU has no round.
        hello = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_APP_CPU name=hello pid=1 "))
        with self.assertRaises(ValueError):
            check_smp(rows[:hello + 1] + ["WOLFOS_APP_SHOOTDOWN pid=1 targets=0x3 acked=0x3"] + rows[hello + 1:])

    def test_moves_must_match_where_a_program_ended(self):
        rows = self.rows()
        for bad in ([r for r in rows if r != MOVE],
                    [MOVE.replace("from=1", "from=0") if r == MOVE else r for r in rows],
                    [MOVE.replace("to=0", "to=1") if r == MOVE else r for r in rows],
                    rows + ["WOLFOS_APP_MIGRATE pid=99 from=1 to=0"]):
            with self.assertRaises(ValueError):
                check_smp(bad)
        # Back to the AP: count ends on AP 1 after two moves.
        back = list(rows)
        back.insert(back.index(MOVE) + 1, "WOLFOS_APP_MIGRATE pid=4 from=0 to=1")
        at = next(i for i, r in enumerate(back) if r.startswith("WOLFOS_APP_CPU name=count "))
        back[at] = back[at].replace("cpu=0", "cpu=1").replace("migrations=1", "migrations=2")
        self.assertIn("1 moved", check_smp(back))
        # No program moving at all fails: the move is required evidence.
        still = [r for r in rows if r not in (MOVE, COUNT_ROUND)]
        at = next(i for i, r in enumerate(still) if r.startswith("WOLFOS_APP_CPU name=count "))
        still[at] = "WOLFOS_APP_CPU name=count pid=4 cpu=1 ran=0x2 slices=3 migrations=0"
        with self.assertRaises(ValueError):
            check_smp(still)

    def test_spin_must_be_preempted_on_the_ap(self):
        rows = self.rows()
        at = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_APP_CPU name=spin "))
        rows[at] = rows[at].replace("slices=5", "slices=1")
        with self.assertRaises(ValueError):
            check_smp(rows)

class SpawnTests(unittest.TestCase):
    """A program's start is read from its own whole line."""

    def started(self, *parts):
        code = "import sys, time\nfor part in sys.argv[1:]:\n sys.stdout.write(part); sys.stdout.flush(); time.sleep(.1)"
        proc = subprocess.Popen([sys.executable, "-c", code, *parts], stdout=subprocess.PIPE, bufsize=0)
        try:
            return wait_spawn(proc, bytearray(), "fetch", time.monotonic() + 20)
        finally:
            proc.kill()
            proc.wait()
            proc.stdout.close()

    def test_half_a_line_after_another_programs_is_waited_for(self):
        # As it came on the serial port in CI: "frames=" of the program
        # before, then the line cut in two.
        before = "WOLFOS_APP_HEAP_FREED pid=2 frames=18\r\n"
        self.assertEqual(self.started(before + "WOLFOS_APP_SPAWN name=fetch pid=3 fra", "mes=9\r\n"), 3)
        self.assertEqual(self.started(before + "WOLFOS_APP_SPAWN name=fetch pid=1", "2 frames=9\r\n"), 12)

    def test_another_line_is_not_a_start(self):
        with self.assertRaises(ValueError):
            self.started("WOLFOS_APP_SPAWN name=fetch pid=x frames=9\r\n")


class RecallTests(unittest.TestCase):
    """ADR-0362: a slice is called back from its AP with an IPI."""

    def rows(self):
        return [row.rstrip("\r") for row in log().splitlines()]

    def test_spin_is_called_back_for_its_kill(self):
        self.assertEqual(check_recall(self.rows()), "1 recall IPIs sent and 1 taken at CPL3")
        self.assertIn("1 recall IPIs sent", validate(log(), SHUTDOWN, 0))

    def test_a_kill_on_the_ap_without_a_recall_fails(self):
        rows = self.rows()
        for bad in ([r for r in rows if r != SPIN_RECALL], [r for r in rows if r != SPIN_RECALLED]):
            with self.assertRaises(ValueError):
                check_recall(bad)
        # Taken before it was sent is no recall.
        swapped = list(rows)
        a, b = swapped.index(SPIN_RECALL), swapped.index(SPIN_RECALLED)
        swapped[a], swapped[b] = swapped[b], swapped[a]
        with self.assertRaises(ValueError):
            check_recall(swapped)

    def test_spin_ending_on_the_bsp_needs_no_kill_recall_but_some_recall(self):
        rows = self.rows()
        at = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_APP_CPU name=spin "))
        rows[at] = rows[at].replace("cpu=1", "cpu=0")
        moved = [r.replace("why=kill", "why=move") for r in rows]
        self.assertIn("1 taken", check_recall(moved))
        with self.assertRaises(ValueError):
            check_recall([r for r in moved if not r.startswith("WOLFOS_APP_RECALLED ")])

    def test_recall_lines_must_be_well_formed_and_name_exited_programs(self):
        rows = self.rows()
        for extra in ("WOLFOS_APP_RECALL pid=3 cpu=0 why=kill", "WOLFOS_APP_RECALL pid=3 cpu=1 why=fun",
                      "WOLFOS_APP_RECALLED pid=99 cpu=1", "WOLFOS_APP_RECALL pid=99 cpu=1 why=move"):
            with self.assertRaises(ValueError, msg=extra):
                check_recall(rows + [extra])

if __name__ == "__main__":
    unittest.main()
