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
SCALE = re.compile(rb"WOLFOS_DESKTOP_SCALE percent=(\d+) logical=(\d+)x(\d+) physical=(\d+),(\d+):(\d+)x(\d+) terminal=(\d+),(\d+)\r?\n")
BG = bytes((0x1b, 0x24, 0x33))
BAR = bytes((0x10, 0x14, 0x1c))
KEYS = {" ": "spc"}


def validate_capture(shot, physical, logical, terminal):
    width, height, data = shot
    lw, lh = logical
    if (width, height) != physical or len(data) != width * height * 3:
        raise ValueError("framebuffer capture is not the requested mode")
    # Reconstruct every physical pixel from the first pixel in each
    # logical cell. The ceil boundaries exactly invert the guest's floor
    # mapping, including noninteger scale factors. Verify both dimensions.
    if lw > width or lh > height:
        raise ValueError("logical canvas is larger than scanout")
    x = [(i * width + lw - 1) // lw for i in range(lw + 1)]
    y = [(i * height + lh - 1) // lh for i in range(lh + 1)]
    stride = width * 3
    for sy in range(lh):
        first = data[y[sy]*stride:(y[sy]+1)*stride]
        expected = b"".join(first[x[i]*3:x[i]*3+3] * (x[i+1]-x[i]) for i in range(lw))
        for py in range(y[sy], y[sy+1]):
            if data[py*stride:(py+1)*stride] != expected:
                raise ValueError(f"physical row {py} does not match the logical pixel grid")

    def pixel(sx, sy):
        i = (y[sy] * width + x[sx]) * 3
        return data[i:i+3]

    if pixel(0, lh-1) != BAR or pixel(lw-1, lh-1) != BAR:
        raise ValueError("taskbar does not reach both physical screen edges")
    tx, ty = terminal
    # The terminal's frame, a pixel wide, may reach an edge of a small canvas.
    corners = [x for x in (0, lw-1) if not tx-1 <= x <= tx+600]
    if not corners or any(pixel(x, lh-21) != BG for x in corners):
        raise ValueError("desktop background above taskbar is incorrect")
    if not (0 <= tx <= lw-600 and 0 <= ty <= lh-400):
        raise ValueError("terminal is outside the logical desktop")
    if pixel(tx+599, ty+399) != b"\0\0\0":
        raise ValueError("WolfTerminal is not drawn")
    if not any(pixel(tx+a,ty+b) == bytes((0xaa,0xaa,0xaa))
               for b in range(30) for a in range(300)):
        raise ValueError("WolfTerminal text is missing")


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


def check_scale(row, percent, screen):
    """The canvas and the terminal's corner of a SCALE line, if they are what
    `percent` of `screen` must give; whole hundreds leave no border."""
    got, lw, lh, x, y, pw, ph, tx, ty = map(int, row)
    if (got, lw, lh) != (percent, screen[0] * 100 // percent, screen[1] * 100 // percent):
        raise ValueError(f"wrong canvas {lw}x{lh} at {got}%, asked for {percent}%")
    if (x, y, pw, ph) != (0, 0, *screen):
        raise ValueError(f"the canvas does not fill the screen: {x},{y} {pw}x{ph}")
    return (lw, lh), (tx, ty)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path, nargs="?")
    parser.add_argument("--iso-root", type=Path, help="copy a built normal ISO root and request the mode")
    parser.add_argument("--limine", type=Path, default=Path("limine/limine"))
    parser.add_argument("--resolution", default="1920x1080")
    parser.add_argument("--bios", type=Path)
    parser.add_argument("--virtio", action="store_true")
    parser.add_argument("--scales", default="", help="interface scales to try, as 100,200")
    args = parser.parse_args()
    requested = tuple(map(int, args.resolution.split("x")))
    if requested not in ((640,480),(800,600),(1280,720),(1920,1080),(2560,1440),(3840,2160),(5120,2880),(7680,4320)):
        parser.error("use an accepted VGA, SVGA, or 16:9 resolution")
    if bool(args.iso) == bool(args.iso_root):
        parser.error("provide either ISO or --iso-root")
    if args.iso and not args.iso.is_file():
        parser.error("ISO missing")
    logical = requested if requested in ((640,480),(800,600)) else (1280,720)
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
            validate_capture(ppm(dump), requested, logical, (tx,ty))
            print(ready.group(0))
            print(view.group(0))
            print(f"PASS: normal WolfDesktop {lw}x{lh} canvas filled {fbw}x{fbh}; all pixels, taskbar and terminal verified")
            for percent in (int(p) for p in args.scales.split(",") if p):
                start = len(out)
                qmp.run("cont")
                for key in (*(KEYS.get(c, c) for c in f"scale {percent}"), "ret"):
                    qmp.run("send-key", keys=[{"type": "qcode", "data": key}])
                    time.sleep(0.12)
                # The settings are saved after the new picture is out.
                while b"WOLFOS_DESKTOP_SETTINGS_SAVED " not in out[start:]:
                    if deadline <= time.monotonic() or not select.select([proc.stdout], [], [], 20)[0]:
                        raise TimeoutError(f"no scale {percent}: {bytes(out[start:])!r}")
                    out.extend(os.read(proc.stdout.fileno(), 65536))
                rows = SCALE.findall(out, start)
                if len(rows) != 1 or b"WOLFOS_DESKTOP_ERROR" in out:
                    raise ValueError(f"{len(rows)} scale changes for one")
                canvas, corner = check_scale(rows[0], percent, requested)
                qmp.run("stop")
                qmp.run("screendump", filename=str(dump))
                validate_capture(ppm(dump), requested, canvas, corner)
                print(f"PASS: scale {percent}% gave a {canvas[0]}x{canvas[1]} canvas; all pixels, taskbar and terminal verified")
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
