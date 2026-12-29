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

from qemu_wolfdisplay_dual_head_smoke import Qmp, connected_loopback, ppm

READY = re.compile(r"WOLFOS_DESKTOP_READY width=(\d+) height=(\d+) at=(\d+),(\d+) terminal=(\d+),(\d+)")
VIEW = re.compile(r"WOLFOS_DESKTOP_VIEWPORT logical=(\d+)x(\d+) framebuffer=(\d+)x(\d+) physical=(\d+),(\d+):(\d+)x(\d+) pitch=(\d+)")
SCALE = re.compile(rb"WOLFOS_DESKTOP_SCALE percent=(\d+) logical=(\d+)x(\d+) shown=(\d+) terminal=(\d+),(\d+)\r?\n")
BG = bytes((0x1b, 0x24, 0x33))
BAR = bytes((0x10, 0x14, 0x1c))
BAR_EDGE = bytes((0x3a, 0x3f, 0x4a))
FRAME = bytes((0x5b, 0x8f, 0xd6))
GREY = bytes((0xaa, 0xaa, 0xaa))
BAR_HEIGHT = 20
STATUS_HEIGHT = 32
# WolfTerminal's grid, and what its frame adds on each side.
GRID = (600, 400)
LEFT, TOP, RIGHT, BOTTOM = 1, 16, 1, 5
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
# take of a machine with a network and sound and no battery.
SIGNS_END = 10
SIGNS_WIDTH = SIGNS_END + 4 * 14


def right_of_text(width, at):
    """The first pixel right of the status bar's text, 100 cells wide."""
    return at(min(6 + GRID[0], width))


def validate_capture(shot, physical, percent, terminal):
    """The desktop fills the screen at `percent`, every edge on the pixel it
    belongs on, and the text has the screen's own detail."""
    width, height, data = shot
    if (width, height) != physical or len(data) != width * height * 3:
        raise ValueError("framebuffer capture is not the requested mode")
    lw, lh = canvas_of(physical, percent)
    stride = width * 3

    def at(unit):
        """The first pixel of a unit: a shape ends where the next starts."""
        return -(-unit * percent // 100)

    def span(y, x0, x1):
        return data[y * stride + x0 * 3:y * stride + x1 * 3]

    # The taskbar: its top edge and its last row, whole.
    bar = at(lh - BAR_HEIGHT)
    if span(bar, 0, width) != BAR_EDGE * width or span(height - 1, 0, width) != BAR * width:
        raise ValueError("taskbar does not reach both physical screen edges")
    if span(bar - 1, 0, 1) == BAR_EDGE or span(max(at(lh - BAR_HEIGHT + 1), bar + 1), 0, 1) != BAR:
        raise ValueError("taskbar does not start on its pixel")

    tx, ty = terminal
    letters = letters_on((lw, lh))
    grid = tuple(side * letters // 100 for side in GRID)
    if not (LEFT <= tx <= lw - grid[0] - RIGHT and TOP <= ty <= lh - grid[1] - BOTTOM):
        raise ValueError("terminal is outside the logical desktop")
    # The status bar fills the top edge from one side to the other, with a
    # line below it and room left of its text.
    top = at(STATUS_HEIGHT)
    line = min(at(STATUS_HEIGHT - 1), top - 1)
    for y in range(line):
        clear = at(lw - SIGNS_END)
        if span(y, 0, at(6)) != BAR * at(6) or span(y, clear, width) != BAR * (width - clear):
            raise ValueError(f"the status bar does not reach both screen edges in row {y}")
        # Between the text and the signs at its end (ADR-0499) it is empty.
        if (gap := span(y, right_of_text(lw, at), at(lw - SIGNS_WIDTH))) != BAR * (len(gap) // 3):
            raise ValueError(f"the status bar is not empty beside its text in row {y}")
    signs = [span(y, at(lw - SIGNS_WIDTH), at(lw - SIGNS_END)) for y in range(line)]
    if all(row == BAR * (len(row) // 3) for row in signs):
        raise ValueError("the status bar has no signs")
    if span(line, 0, width) != BAR_EDGE * width or span(top, 0, 1) != BG:
        raise ValueError("the status bar does not end on its pixel")
    # Nothing is left of the terminal but the desktop, in every row between
    # the bars.
    clear = at(tx - LEFT)
    for y in range(top, bar):
        if span(y, 0, clear) != BG * clear:
            raise ValueError(f"desktop background is incorrect in row {y}")
    # The frame of the focused terminal, on all sides.
    x0, x1 = at(tx - LEFT), at(tx + grid[0] + RIGHT)
    y0, y1 = at(ty - TOP), at(ty + grid[1] + BOTTOM)
    if span(y0, x0, x1) != FRAME * (x1 - x0) or span(y0 - 1, x0, x1) == FRAME * (x1 - x0):
        raise ValueError("WolfTerminal's top edge is not on its pixels")
    for y in range(y0, y1):
        if span(y, x0, x0 + 1) != FRAME or span(y, x1 - 1, x1) != FRAME:
            raise ValueError(f"WolfTerminal's sides are not on their pixels in row {y}")
        if x1 < width and span(y, x1, x1 + 1) == FRAME:
            raise ValueError(f"WolfTerminal is too wide in row {y}")
    left, right = at(tx), at(tx + grid[0])
    for y in (at(ty + grid[1]) - 2, at(ty + grid[1]) - 1):
        if span(y, right - 60, right) != bytes(60 * 3):
            raise ValueError("WolfTerminal is not drawn")

    # The first line's text: exact points at its own size, and smooth edges,
    # which a picture merely enlarged would not have, at any other.
    lines = [span(y, left, at(tx + 300)) for y in range(at(ty), at(ty + 10))]
    colours = {line[i:i + 3] for line in lines for i in range(0, len(line), 3)}
    if GREY not in colours:
        raise ValueError("WolfTerminal text is missing")
    between = [c for c in colours if c[0] == c[1] == c[2] and c not in (bytes(3), GREY, b"\xff\xff\xff")]
    drawn = percent * letters // 100
    if drawn == 100 and between:
        raise ValueError("text at its own size is not drawn point by point")
    if drawn != 100 and not between:
        raise ValueError("text is not drawn at the screen's resolution")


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
