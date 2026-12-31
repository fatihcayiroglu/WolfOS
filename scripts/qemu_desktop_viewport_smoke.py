#!/usr/bin/env python3
"""Probe the normal boot desktop, not the isolated VirtIO scanout scene.

With `--scales` the interface scale is then changed by typing `scale N` in
WolfTerminal, and the picture is checked again for each (ADR-0432)."""
import argparse
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import tempfile
import time

import desktop_look as look
from qemu_wolfdisplay_dual_head_smoke import Qmp, connected_loopback, ppm

READY = re.compile(r"WOLFOS_DESKTOP_READY width=(\d+) height=(\d+) at=(\d+),(\d+) terminal=(\d+),(\d+)")
VIEW = re.compile(r"WOLFOS_DESKTOP_VIEWPORT logical=(\d+)x(\d+) framebuffer=(\d+)x(\d+) physical=(\d+),(\d+):(\d+)x(\d+) pitch=(\d+)")
SCALE = re.compile(rb"WOLFOS_DESKTOP_SCALE percent=(\d+) logical=(\d+)x(\d+) shown=(\d+) terminal=(\d+),(\d+)\r?\n")
# WolfTerminal's edge while it is focused, its letters and what is behind them.
FRAME = bytes(look.between(look.NIGHT["line"], look.AMBER, 90))
GREY = bytes(look.LETTERS)
INK = bytes(look.TERMINAL)
BAR_EDGE = bytes(look.NIGHT["line"])
BAR_HEIGHT, STATUS_HEIGHT = look.TASKBAR_H, look.STATUS_H
# What WolfTerminal's frame adds on each side, how round its corners are and
# how far its shadow reaches.
LEFT, TOP, RIGHT, BOTTOM = look.BORDER, look.TITLE_H, look.BORDER, look.GRIP
CORNER, SHADOW = 9, 22
KEYS = {" ": "spc"}
# What each size is shown at when the screen doesn't say how large it is.
PERCENT = {(640, 480): 100, (800, 600): 100, (1024, 768): 100, (1280, 720): 100, (1280, 800): 100,
           (1366, 768): 100, (1600, 900): 125, (1920, 1080): 150, (2560, 1440): 200, (3440, 1440): 200,
           (3840, 2160): 300, (5120, 2880): 400, (7680, 4320): 400}


def canvas_of(screen, percent):
    """The canvas that fills `screen`: up to the unit its last pixel shows."""
    return tuple((pixels - 1) * 100 // percent + 1 for pixels in screen)


def letters_on(canvas):
    """How large WolfTerminal's text is on a canvas until someone chooses, as
    `letters` in model/src/screen_setup.rs."""
    return 150 if canvas[0] >= 1600 and canvas[1] >= 900 else 100


# The signs at the status bar's right end: where they stop, and the most they
# take of a machine with a network and sound and no battery, with the clock
# and the keyboard's layout; and the most its text takes: what a command just did.
SIGNS_END = 10
SIGNS_WIDTH = 200
TEXT_WIDTH = 560


def terminal_cell(canvas):
    """The cells of WolfTerminal's text on a canvas, in units."""
    percent = letters_on(canvas) if canvas[0] >= 800 else 75
    return tuple(side * percent // 100 for side in look.EVEN)


def terminal_grid(cell, edge):
    """How large the inside of WolfTerminal is, around whole cells: it keeps what it had when
    the screen changes. `edge(cols, rows)` tells whether the frame of the
    focused window ends where that many cells would, to the pixel."""
    cols = [n for n in range(20, 133) if edge(n, None)]
    rows = [n for n in range(5, 51) if edge(None, n)]
    if len(cols) != 1 or len(rows) != 1:
        raise ValueError(f"WolfTerminal's frame does not end around whole cells: {cols} by {rows}")
    return look.inside((cols[0], rows[0]), cell)


def validate_capture(shot, physical, percent, terminal, ground=None):
    """The desktop fills the screen at `percent`, every edge on the pixel it
    belongs on, what is behind the windows as this machine works it out from
    the same source, and the text in the screen's own detail."""
    width, height, data = shot
    if (width, height) != physical or len(data) != width * height * 3:
        raise ValueError("framebuffer capture is not the requested mode")
    lw, lh = canvas_of(physical, percent)
    ground = ground or look.ground(width, height, percent)
    stride = width * 3

    def at(unit):
        """The first pixel of a unit: a shape ends where the next starts."""
        return -(-unit * percent // 100)

    def span(y, x0, x1, of=data):
        return of[y * stride + x0 * 3:y * stride + x1 * 3]

    def bare(y, x0, x1):
        """Whether nothing is drawn there: only the ground and the bars."""
        return span(y, x0, x1) == span(y, x0, x1, ground)

    # The taskbar: its top edge and what is below its buttons, whole.
    bar = at(lh - BAR_HEIGHT)
    if span(bar, 0, width) != BAR_EDGE * width or not bare(height - 1, 0, width):
        raise ValueError("taskbar does not reach both physical screen edges")
    if span(bar - 1, 0, 1) == BAR_EDGE or not bare(max(at(lh - BAR_HEIGHT + 1), bar + 1), 0, 1):
        raise ValueError("taskbar does not start on its pixel")

    tx, ty = terminal
    cell = terminal_cell((lw, lh))

    def edge(cols, rows):
        # Looked at beside the corner: there only the edge has its colour.
        x, y = at(tx + 30), at(ty + 30)
        if cols:
            x = at(tx + look.inside((cols, 0), cell)[0] + RIGHT) - 1
        else:
            y = at(ty + look.inside((0, rows), cell)[1] + BOTTOM) - 1
        return x < width and y < height and span(y, x, x + 1) == FRAME

    grid = terminal_grid(cell, edge)
    if not (LEFT <= tx <= lw - grid[0] - RIGHT and TOP <= ty <= lh - grid[1] - BOTTOM):
        raise ValueError("terminal is outside the logical desktop")
    # The status bar fills the top edge from one side to the other, with a
    # line below it and room left of its text.
    top = at(STATUS_HEIGHT)
    line = min(at(STATUS_HEIGHT - 1), top - 1)
    for y in range(line):
        if not bare(y, 0, at(8)) or not bare(y, at(lw - SIGNS_END + 2), width):
            raise ValueError(f"the status bar does not reach both screen edges in row {y}")
        # Between the text and the signs at its end (ADR-0499) it is empty.
        if not bare(y, at(TEXT_WIDTH), at(lw - SIGNS_WIDTH)):
            raise ValueError(f"the status bar is not empty beside its text in row {y}")
    if all(bare(y, at(lw - SIGNS_WIDTH), at(lw - SIGNS_END)) for y in range(line)):
        raise ValueError("the status bar has no signs")
    if span(line, 0, width) != BAR_EDGE * width or not bare(top, 0, 1):
        raise ValueError("the status bar does not end on its pixel")
    # Nothing is left of the terminal and its shadow but the desktop, in
    # every row between the bars.
    clear = at(max(tx - LEFT - SHADOW, 0))
    for y in range(top, bar):
        if not bare(y, 0, clear):
            raise ValueError(f"desktop background is incorrect in row {y}")
    # The frame of the focused terminal, on all sides between its corners.
    x0, x1 = at(tx - LEFT), at(tx + grid[0] + RIGHT)
    y0, y1 = at(ty - TOP), at(ty + grid[1] + BOTTOM)
    round_ = at(CORNER) + 1
    middle = x1 - x0 - 2 * round_
    if span(y0, x0 + round_, x1 - round_) != FRAME * middle or span(y0 - 1, x0 + round_, x1 - round_) == FRAME * middle:
        raise ValueError("WolfTerminal's top edge is not on its pixels")
    if span(y1 - 1, x0 + round_, x1 - round_) != FRAME * middle:
        raise ValueError("WolfTerminal's bottom edge is not on its pixels")
    for y in range(y0 + round_, y1 - round_):
        if span(y, x0, x0 + 1) != FRAME or span(y, x1 - 1, x1) != FRAME:
            raise ValueError(f"WolfTerminal's sides are not on their pixels in row {y}")
        if x1 < width and span(y, x1, x1 + 1) == FRAME:
            raise ValueError(f"WolfTerminal is too wide in row {y}")
    left, right = at(tx), at(tx + grid[0])
    for y in (at(ty + grid[1]) - 2, at(ty + grid[1]) - 1):
        if span(y, right - 80, right - 20) != INK * 60:
            raise ValueError("WolfTerminal is not drawn")

    # The first line's text: letters whose edges are smooth at any size, and
    # as large as its cells.
    paper = look.PAPER
    left += at(tx + paper[0]) - at(tx)
    rows = range(at(ty + paper[1]), at(ty + paper[1] + cell[1]))
    lines = [span(y, left, at(tx + paper[0] + 38 * cell[0])) for y in rows]
    colours = {line[i:i + 3] for line in lines for i in range(0, len(line), 3)}
    if GREY not in colours:
        raise ValueError("WolfTerminal text is missing")
    if len([c for c in colours if INK < c < GREY]) < 8:
        raise ValueError("text is not drawn at the screen's resolution")
    # An enlarged picture has every pixel next to one like it.
    if percent >= 200 and all(line[i:i + 3] == line[i + 3:i + 6] for line in lines for i in range(0, len(line) - 3, 6)):
        raise ValueError("text is not drawn at the screen's resolution")
    inked = [n for n, line in enumerate(lines) if line != INK * (len(line) // 3)]
    if not inked or not len(lines) // 2 <= inked[-1] - inked[0] + 1 <= len(lines):
        raise ValueError("text is not as large as its cells")


def check_scale(row, asked, screen):
    """The scale shown and the terminal's corner of a SCALE line, if they are
    what `asked` percent of `screen` must give."""
    got, lw, lh, shown, tx, ty = map(int, row)
    percent = asked or PERCENT[screen]
    if (got, shown, (lw, lh)) != (asked, percent, canvas_of(screen, percent)):
        raise ValueError(f"wrong canvas {lw}x{lh} at {got}%, asked for {asked}%")
    return percent, (tx, ty)


def make_requested_iso(root, limine, work, requested):
    target = work / "root"
    shutil.copytree(root, target)
    with (target / "boot/limine/limine.conf").open("a") as config:
        config.write(f"\n    resolution: {requested[0]}x{requested[1]}x32\n")
    iso = work / "desktop.iso"
    subprocess.run(["xorriso", "-as", "mkisofs", "-b", "boot/limine/limine-bios-cd.bin",
                    "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table",
                    "--efi-boot", "boot/limine/limine-uefi-cd.bin", "-efi-boot-part",
                    "--efi-boot-image", "--protective-msdos-label", "-o", str(iso),
                    str(target)], check=True, capture_output=True)
    subprocess.run([str(limine.resolve()), "bios-install", str(iso)],
                   check=True, capture_output=True)
    return iso


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path, nargs="?")
    parser.add_argument("--iso-root", type=Path, help="copy a built normal ISO root and request the mode")
    parser.add_argument("--limine", type=Path, default=Path("limine/limine"))
    parser.add_argument("--resolution", default="1920x1080")
    parser.add_argument("--bios", type=Path)
    parser.add_argument("--virtio", action="store_true")
    parser.add_argument("--scales", default="", help="interface scales to try, as 100,200,auto")
    args = parser.parse_args()
    requested = tuple(map(int, args.resolution.split("x")))
    if requested not in PERCENT:
        parser.error(f"use one of {', '.join(f'{w}x{h}' for w, h in PERCENT)}")
    if bool(args.iso) == bool(args.iso_root):
        parser.error("provide either ISO or --iso-root")
    if args.iso and not args.iso.is_file():
        parser.error("ISO missing")
    logical = canvas_of(requested, PERCENT[requested])
    with tempfile.TemporaryDirectory(prefix="wolfos-viewport-") as work, tempfile.TemporaryFile() as stderr:
        try:
            iso = args.iso or make_requested_iso(args.iso_root, args.limine, Path(work), requested)
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"FAIL: cannot build requested-mode ISO: {error}")
            return 1
        host, guest = connected_loopback()
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
               "-display", "none", "-serial", "stdio", "-monitor", "none",
               "-no-reboot", "-S", "-cdrom", str(iso.resolve()), "-boot", "d",
               "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}",
               "-mon", "chardev=wolfqmp,mode=control", "-vga", "none"]
        if args.virtio:
            cmd += ["-device", f"virtio-vga,xres={requested[0]},yres={requested[1]}"]
        else:
            cmd += ["-device", f"VGA,vgamem_mb={128 if requested == (7680,4320) else 64}"]
        if args.bios:
            cmd += ["-bios", str(args.bios.resolve())]
        proc = None
        qmp = None
        out = bytearray()
        try:
            proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=stderr,
                                    pass_fds=(guest.fileno(),))
            guest.close()
            qmp = Qmp(host)
            qmp.run("cont")
            deadline = time.monotonic()+120
            while not re.search(rb"(?m)^WOLFOS_DESKTOP_VIEWPORT [^\r\n]*\r?\n", out):
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([proc.stdout], [], [], remaining)[0]:
                    raise TimeoutError("desktop viewport never became ready")
                got = os.read(proc.stdout.fileno(), 65536)
                if not got:
                    raise RuntimeError("guest exited before viewport")
                out.extend(got)
                if b"WOLFOS_DESKTOP_UNAVAILABLE" in out or len(out)>2_000_000:
                    raise RuntimeError("desktop refused to start or excessive boot output")
            serial = out.decode(errors="replace")
            ready = READY.search(serial)
            view = VIEW.search(serial)
            if not ready or not view or "WOLFOS_DESKTOP_ERROR" in serial:
                raise ValueError("guest did not report healthy desktop and viewport")
            lw, lh, fbw, fbh, x, y, pw, ph, pitch = map(int,view.groups())
            if (lw,lh) != logical or (fbw,fbh) != requested or (x,y,pw,ph) != (0,0,*requested) or pitch < fbw*4:
                raise ValueError(f"wrong viewport: {view.group(0)}")
            rw,rh,rx,ry,tx,ty=map(int,ready.groups())
            if (rw,rh,rx,ry)!=(lw,lh,0,0):
                raise ValueError("desk and viewport disagree")
            qmp.run("stop")
            dump=Path(work)/"desktop.ppm"
            qmp.run("screendump", filename=str(dump))
            validate_capture(ppm(dump), requested, PERCENT[requested], (tx,ty))
            print(ready.group(0))
            print(view.group(0))
            print(f"PASS: normal WolfDesktop {lw}x{lh} canvas filled {fbw}x{fbh} at {PERCENT[requested]}%; background, taskbar, frame and text verified")
            for name in filter(None, args.scales.split(",")):
                percent = 0 if name == "auto" else int(name)
                start = len(out)
                qmp.run("cont")
                for key in (*(KEYS.get(c, c) for c in f"scale {name}"), "ret"):
                    qmp.run("send-key", keys=[{"type": "qcode", "data": key}])
                    time.sleep(0.12)
                # The settings are saved after the new picture is out.
                while b"WOLFOS_DESKTOP_SETTINGS_SAVED " not in out[start:]:
                    if deadline <= time.monotonic() or not select.select([proc.stdout], [], [], 20)[0]:
                        raise TimeoutError(f"no scale {name}: {bytes(out[start:])!r}")
                    out.extend(os.read(proc.stdout.fileno(), 65536))
                rows = SCALE.findall(out, start)
                if len(rows) != 1 or b"WOLFOS_DESKTOP_ERROR" in out:
                    raise ValueError(f"{len(rows)} scale changes for one")
                shown, corner = check_scale(rows[0], percent, requested)
                qmp.run("stop")
                qmp.run("screendump", filename=str(dump))
                validate_capture(ppm(dump), requested, shown, corner)
                print(f"PASS: scale {name} gave a {"x".join(map(str, canvas_of(requested, shown)))} canvas; background, taskbar, frame and text verified")
            return 0
        except (OSError, ValueError, RuntimeError, TimeoutError) as error:
            print(out.decode(errors="replace"))
            stderr.seek(0)
            print(stderr.read().decode(errors="replace"))
            print(f"FAIL: {error}")
            return 1
        finally:
            guest.close()
            if qmp:
                qmp.close()
            else:
                host.close()
            if proc:
                proc.kill()
                proc.wait()


if __name__ == "__main__":
    raise SystemExit(main())
