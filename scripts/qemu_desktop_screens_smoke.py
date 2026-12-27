#!/usr/bin/env python3
"""Change the normal desktop's screens while it runs (ADR-0436).

On QEMU's standard VGA with a second one beside it: a size nobody confirms
goes back by itself, each offered size up to 8K is set and confirmed from
WolfTerminal and checked pixel by pixel, the pointer crosses to the second
screen, and that one is resized and switched off. Then on a VirtIO adapter,
whose size WolfOS can't set, with a `bochs-display` as the second screen."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile
import threading
import time

from qemu_desktop_viewport_smoke import BG, READY, SCALE, validate_capture
from qemu_wolfdisplay_dual_head_smoke import Qmp, connected_loopback, ppm

SIZES = ("640x480", "800x600", "1024x768", "1280x720", "1280x800",
         "1920x1080", "2560x1440", "3840x2160", "7680x4320")
LINE = r"WOLFOS_DESKTOP_SCREEN screen=(%s) size=(\d+x\d+|off)(?: logical=(\d+)x(\d+) left=(\d+) physical=(\d+),(\d+):(\d+)x(\d+))?\r?\n"
# A change of the first also moves the second's part of the desktop.
FIRST, SECOND = (re.compile(LINE % n) for n in "12")
ADAPTER = re.compile(r"WOLFOS_DESKTOP_ADAPTER screen=(\d) size=(\d+x\d+) offered=0x([0-9a-f]+) dma=0\r?\n")
# WolfTerminal starts on the Turkish Q layout.
KEYS = {" ": "spc", "i": "apostrophe"}
BAD = ("WOLFOS_DESKTOP_ERROR", "WOLFOS_DESKTOP_UNAVAILABLE", "WOLFOS_DESKTOP_SCREEN_REFUSED", "WOLFOS_PANIC", "KERNEL PANIC")


def size_of(text):
    width, height = map(int, text.split("x"))
    return width, height


def inside(shot, row):
    """The canvas's part of a capture whose size and border are what the
    SCREEN line `row` says."""
    width, height, data = shot
    left, top, w, h = map(int, row[5:9])
    if (width, height) != size_of(row[1]):
        raise ValueError(f"captured {width}x{height}, the desktop says {row[1]}")
    if (left, top, w, h) == (0, 0, width, height):
        return shot
    stride = width * 3
    for y in range(height):
        line = data[y * stride:(y + 1) * stride]
        border = line if not top <= y < top + h else line[:left * 3] + line[(left + w) * 3:]
        if border != BG * (len(border) // 3):
            raise ValueError(f"row {y} is not background outside the canvas")
    return w, h, b"".join(data[y * stride + left * 3:y * stride + (left + w) * 3] for y in range(top, top + h))


def blank(shot):
    """Whether a capture is background from edge to edge."""
    width, height, data = shot
    return data == BG * (width * height)


class Guest:
    def __init__(self, iso, devices, work, more=()):
        host, guest = connected_loopback()
        self.work = work
        command = ["qemu-system-x86_64", "-M", "q35", "-m", "768M", "-smp", "2", "-display", "none",
                   "-serial", "stdio", "-monitor", "none", "-no-reboot", "-cdrom", str(iso.resolve()), "-boot", "d",
                   "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}", "-mon", "chardev=wolfqmp,mode=control",
                   "-vga", "none"]
        for device in devices:
            command += ["-device", device]
        command += more
        self.proc = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, pass_fds=(guest.fileno(),))
        guest.close()
        self.qmp = Qmp(host)
        self.text = ""
        self.lock = threading.Condition()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.proc.stdout:
            with self.lock:
                self.text += line.decode(errors="replace")
                self.lock.notify_all()
        with self.lock:
            self.text += "\nQEMU_ENDED\n"
            self.lock.notify_all()

    def wait(self, pattern, start=0, seconds=60):
        """The first match after `start`."""
        deadline = time.monotonic() + seconds
        with self.lock:
            while True:
                bad = next((b for b in BAD + ("QEMU_ENDED",) if b in self.text), None)
                if bad:
                    raise RuntimeError(f"guest said {bad}")
                match = re.compile(pattern).search(self.text, start)
                if match:
                    return match
                if not self.lock.wait(max(0, deadline - time.monotonic())) and time.monotonic() >= deadline:
                    raise TimeoutError(f"no {pattern!r}")

    def mark(self):
        with self.lock:
            return len(self.text)

    def press(self, *held):
        self.qmp.run("send-key", keys=[{"type": "qcode", "data": key} for key in held])
        time.sleep(0.12)

    def type(self, line):
        for c in line:
            self.press(KEYS.get(c, c))
        self.press("ret")

    def move(self, dx, dy):
        self.qmp.run("input-send-event", events=[
            {"type": "rel", "data": {"axis": axis, "value": value}} for axis, value in (("x", dx), ("y", dy))])
        time.sleep(0.05)

    def capture(self, device):
        # The picture is out once the guest waits for input again.
        time.sleep(1.0)
        path = self.work / "screen.ppm"
        self.qmp.run("screendump", filename=str(path), device=device, head=0)
        return ppm(path)

    def close(self):
        self.qmp.close()
        self.proc.kill()
        self.proc.wait()


def check_first(guest, row, start):
    # Asked for at `start`; the line before may still have been on its way.
    scale = list(SCALE.finditer(guest.text[start:].encode()))
    if not scale:
        raise ValueError("the first screen changed without a SCALE line")
    logical = (int(row[2]), int(row[3]))
    shot = inside(guest.capture("one"), row)
    validate_capture(shot, shot[:2], logical, (int(scale[-1][8]), int(scale[-1][9])))


def standard(iso, work):
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=256", "secondary-vga,id=two,vgamem_mb=64"], work)
    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        found = {row[0]: row for row in ADAPTER.findall(guest.text)}
        if set(found) != {"1", "2"} or found["1"][2] != "1ff" or found["2"][2] != "ff" or found["2"][1] != "1280x720":
            raise ValueError(f"wrong adapters: {found}")
        first = found["1"][1]
        if not blank(guest.capture("two")):
            raise ValueError("the second screen is not the empty desktop")
        print(f"PASS: started on {first} with a second screen of 1280x720 beside it")

        start = guest.mark()
        guest.type("resolution 1920x1080")
        tried = guest.wait(FIRST, start)
        if tried[2] != "1920x1080":
            raise ValueError(f"wrong change: {tried[0]}")
        begun = time.monotonic()
        # The pointer never rests, and that must not put it off.
        back = None
        while back is None and time.monotonic() - begun < 40:
            guest.move(3, 0)
            guest.move(-3, 0)
            back = FIRST.search(guest.text, tried.end())
        if back is None:
            raise ValueError("a size nobody confirmed stayed")
        waited = time.monotonic() - begun
        if back[2] != first or not 14 <= waited <= 25:
            raise ValueError(f"went to {back[2]} after {waited:.1f} s")
        if "WOLFOS_DESKTOP_SETTINGS_SAVED" in guest.text[start:]:
            raise ValueError("an unconfirmed size was kept")
        print(f"PASS: a size nobody confirmed went back to {first} after {waited:.0f} s, and was not kept")

        shown = first
        for size in SIZES:
            if size == shown:
                continue
            start = guest.mark()
            guest.type(f"resolution {size}")
            row = guest.wait(FIRST, start)
            if row[2] != size:
                raise ValueError(f"asked for {size}: {row[0]}")
            guest.press("ret")
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
            check_first(guest, row.groups(), start)
            shown = size
            print(f"PASS: {size} set, confirmed and kept; {row[3]}x{row[4]} canvas verified pixel by pixel")

        start = guest.mark()
        guest.type("resolution 2 1920x1080")
        row = guest.wait(SECOND, start)
        if row[2] != "1920x1080":
            raise ValueError(f"wrong second screen: {row[0]}")
        guest.press("ret")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        if not blank(guest.capture("two")):
            raise ValueError("the resized second screen is not the empty desktop")
        # From the middle of the first canvas to the middle of the second.
        for _ in range(int(row[5]) // 100):
            guest.move(100, 0)
        width, height, data = guest.capture("two")
        arrow = [i // 3 for i in range(0, len(data), 3) if data[i:i + 3] != BG]
        columns, rows = {i % width for i in arrow}, {i // width for i in arrow}
        if (width, height) != (1920, 1080) or not arrow or max(columns) - min(columns) > 60 or max(rows) - min(rows) > 60:
            raise ValueError(f"the arrow is not on the second screen: {len(arrow)} pixels")
        print("PASS: the second screen took 1920x1080 and the pointer crossed to it")

        start = guest.mark()
        guest.type("resolution 2 off")
        row = guest.wait(SECOND, start)
        if row[2] != "off":
            raise ValueError(f"the second screen is not off: {row[0]}")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        if BG in set(zip(*[iter(guest.capture("two")[2])] * 3)):
            raise ValueError("a screen switched off still shows the desktop")
        start = guest.mark()
        guest.type("halt")
        guest.wait("WOLFOS_DESKTOP_HALT", start)
        print("PASS: the second screen was switched off and the desktop went on")
    except Exception:
        print(guest.text[-6000:])
        raise
    finally:
        guest.close()


def fixed(iso, work):
    guest = Guest(iso, ["virtio-vga,id=one", "bochs-display,id=two"], work)
    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        rows = ADAPTER.findall(guest.text)
        if [row[0] for row in rows] != ["2"]:
            raise ValueError(f"wrong adapters: {rows}")
        if not blank(guest.capture("two")):
            raise ValueError("the second screen is not the empty desktop")
        before = guest.capture("one")[:2]
        start = guest.mark()
        guest.type("resolution 1920x1080")
        guest.wait("WOLFOS_DESKTOP_COMMAND name=resolution", start)
        if guest.capture("one")[:2] != before or FIRST.search(guest.text, start):
            raise ValueError("a screen of the firmware's changed")
        print("PASS: a VirtIO screen kept its firmware size beside a bochs-display")
    except Exception:
        print(guest.text[-6000:])
        raise
    finally:
        guest.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    args = parser.parse_args()
    if not args.iso.is_file():
        parser.error("ISO missing")
    with tempfile.TemporaryDirectory(prefix="wolfos-screens-") as work:
        try:
            standard(args.iso, Path(work))
            fixed(args.iso, Path(work))
        except (OSError, ValueError, RuntimeError, TimeoutError) as error:
            print(f"FAIL: {error}")
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
