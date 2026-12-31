#!/usr/bin/env python3
"""Change the normal desktop's screens while it runs (ADR-0436).

On QEMU's standard VGA with a second one beside it: a size nobody confirms
goes back by itself, each offered size up to 8K is set and confirmed from
WolfTerminal and its picture checked, the pointer crosses to the second
screen, and that one is resized and switched off. Then on a VirtIO adapter,
whose size WolfOS can't set, with a `bochs-display` as the second screen.
Then how two screens stand (ADR-0455): left and right, the bars on the second,
that one turned, and both showing the same, each compared pixel by pixel.
Last a window dragged to a screen with twice the pixels to a unit: its text is
drawn anew, the same as on a screen that always had them."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile
import threading
import time

import desktop_look as look
from qemu_desktop_viewport_smoke import PERCENT, READY, SCALE, canvas_of, check_scale, validate_capture
from qemu_wolfdisplay_dual_head_smoke import Qmp, connected_loopback, ppm

SIZES = ("640x480", "800x600", "1024x768", "1280x720", "1280x800", "1600x900",
         "1920x1080", "2560x1440", "3440x1440", "3840x2160", "5120x2880", "7680x4320")
LINE = r"WOLFOS_DESKTOP_SCREEN screen=(%s) size=(\d+x\d+|off)(?: logical=(\d+)x(\d+) left=(\d+) percent=(\d+)((?: (?:top|turn|inset)=[\dx-]+)*))?\r?\n"
# A change of the first also moves the second's part of the desktop.
FIRST, SECOND = (re.compile(LINE % n) for n in "12")
ADAPTER = re.compile(r"WOLFOS_DESKTOP_ADAPTER screen=(\d) size=(\d+x\d+) offered=0x([0-9a-f]+) mm=(\d+)x(\d+) dma=0\r?\n")
# WolfTerminal starts on the Turkish Q layout.
KEYS = {" ": "spc", "i": "apostrophe"}
BAD = ("WOLFOS_DESKTOP_ERROR", "WOLFOS_DESKTOP_UNAVAILABLE", "WOLFOS_DESKTOP_SCREEN_REFUSED", "WOLFOS_PANIC", "KERNEL PANIC")


def size_of(text):
    width, height = map(int, text.split("x"))
    return width, height


def whole(shot, row):
    """A capture of the size the SCREEN line `row` says."""
    if shot[:2] != size_of(row[1]):
        raise ValueError(f"captured {shot[0]}x{shot[1]}, the desktop says {row[1]}")
    return shot


def bare(shot, bars=False, percent=None):
    """What a screen of a capture's size shows with no window on it."""
    width, height, _ = shot
    return width, height, look.ground(width, height, percent or PERCENT.get((width, height), 100), bars)


def blank(shot):
    """Whether a capture is background from edge to edge."""
    return shot == bare(shot)


def shape(shot, x, y, w, h):
    """Which pixels of a part differ clearly from the ground with its bars:
    what is drawn there, on whatever lies behind it."""
    rows = zip(part(shot, x, y, w, h), part(bare(shot, bars=True), x, y, w, h))
    return [[max(abs(a - b) for a, b in zip(one[i:i + 3], other[i:i + 3])) > 40 for i in range(0, len(one), 3)] for one, other in rows]


def upright(shot, turn):
    """A capture of a screen turned `turn` degrees, as one reads it."""
    width, height, data = shot
    pixels = [data[i:i + 3] for i in range(0, len(data), 3)]
    lines = [pixels[y * width:(y + 1) * width] for y in range(height)]
    for _ in range(turn // 90):
        # Undo a quarter turn clockwise.
        lines = [list(line) for line in zip(*lines)][::-1]
    return len(lines[0]), len(lines), b"".join(b"".join(line) for line in lines)


def part(shot, x, y, w, h):
    """The rows of a part of a capture."""
    width, _, data = shot
    return [data[(row * width + x) * 3:(row * width + x + w) * 3] for row in range(y, y + h)]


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
                bad = next((b for b in BAD if b in self.text), None)
                if bad:
                    raise RuntimeError(f"guest said {bad}")
                match = re.compile(pattern).search(self.text, start)
                if match:
                    return match
                # Only now: it may have said what is waited for and ended at once.
                if "QEMU_ENDED" in self.text:
                    raise RuntimeError("QEMU ended")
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

    def wheel(self, steps):
        """Turned towards the user, or away with less than none."""
        name = "wheel-down" if steps > 0 else "wheel-up"
        for _ in range(abs(steps)):
            for down in (True, False):
                self.qmp.run("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": name}}])
                time.sleep(0.05)

    def capture(self, device):
        # The picture is out once the guest waits for input again. A large
        # screen on a busy host takes longer: it is out when it stays as it is.
        time.sleep(0.85)
        path, earlier = self.work / "screen.ppm", None
        for _ in range(20):
            self.qmp.run("screendump", filename=str(path), device=device, head=0)
            dumped = path.read_bytes()
            if dumped == earlier:
                break
            earlier = dumped
            time.sleep(0.15)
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
    screen = size_of(row[1])
    percent, corner = check_scale(scale[-1].groups(), 0, screen)
    if (tuple(map(int, row[2:4])), row[4], int(row[5])) != (canvas_of(screen, percent), "0", percent):
        raise ValueError(f"wrong canvas for {row[1]}: {row}")
    validate_capture(whole(guest.capture("one"), row), screen, percent, corner)


def standard(iso, work):
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=256", "secondary-vga,id=two,vgamem_mb=64"], work)
    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        found = {row[0]: row for row in ADAPTER.findall(guest.text)}
        if set(found) != {"1", "2"} or found["1"][2] != "1fdf" or found["2"][2] != "fdf" or found["2"][1] != "1280x720" \
                or any(int(n) < 100 for row in found.values() for n in row[3:]):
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
            print(f"PASS: {size} set, confirmed and kept; {row[3]}x{row[4]} canvas at {row[6]}% verified")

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
        empty = bare((width, height, data))[2]
        arrow = [i // 3 for i in range(0, len(data), 3) if data[i:i + 3] != empty[i:i + 3]]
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
        off = guest.capture("two")
        lit = bare(off)[2]
        if sum(off[2][i:i + 3] == lit[i:i + 3] for i in range(0, len(lit), 3)) > len(lit) // 300:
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


def arranged(iso, work):
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=32", "secondary-vga,id=two,vgamem_mb=32"], work)

    def change(line, first, second, keep=True):
        """Type `line` and check what both screens then say: where their part
        begins, and the rest of the line."""
        start = guest.mark()
        guest.type(line)
        for pattern, want in ((FIRST, first), (SECOND, second)):
            if want:
                row = guest.wait(pattern, start)
                if (row[5], row[7]) != want:
                    raise ValueError(f"{line}: {row[0]}")
        if keep:
            guest.press("ret")
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        return start

    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        guest.type("scale 100")
        whole_first = guest.capture("one")
        (w, h), (w2, h2) = whole_first[:2], (1280, 720)

        start = change("screens second left", (str(w2), ""), None, keep=False)
        # It may go back while the picture is looked at.
        shown = guest.mark()
        if not blank(guest.capture("two")):
            raise ValueError("the second screen at the left is not the empty desktop")
        back = guest.wait(LINE % "1", shown, 25)
        if back[5] != "0" or "WOLFOS_DESKTOP_SETTINGS_SAVED" in guest.text[start:]:
            raise ValueError(f"an arrangement nobody confirmed stayed: {back[0]}")
        print("PASS: the second screen stood at the left, and went back when nobody confirmed it")

        change("screens primary 2", None, None)
        # The Wolf button without its round corners, and the wolf at the top left.
        button = lambda shot: part(shot, shot[0] - 58, shot[1] - 28, 48, 20)
        sign = lambda shot: shape(shot, 8, 4, 24, 24)
        shot = guest.capture("two")
        name, bar = sign(whole_first), button(whole_first)
        if button(shot) != bar:
            raise ValueError("the taskbar is not on the second screen")
        if sign(shot) != name or sum(map(sum, name)) < 60:
            raise ValueError("the status bar is not on the second screen")
        left = guest.capture("one")
        if part(left, 0, 0, w, 30) + part(left, 0, h - 36, w, 36) != part(bare(left), 0, 0, w, 30) + part(bare(left), 0, h - 36, w, 36):
            raise ValueError("the first screen still has the bars")
        print("PASS: the bars moved to the second screen")

        for turn in (90, 180, 270):
            change(f"screens turn 2 {turn}", None, (str(w), f" turn={turn}"))
            got = guest.capture("two")
            if got[:2] != (w2, h2):
                raise ValueError(f"turning changed the screen's size to {got[:2]}")
            got = upright(got, turn)
            size = (w2, h2) if turn == 180 else (h2, w2)
            if got[:2] != size or sign(got) != name or button(got) != bar:
                raise ValueError(f"the picture turned by {turn} is not the desktop")
            # Between the bars, where no window is, the land stands upright too.
            rows = slice(size[1] - 60, size[1] - 40)
            if part(got, 0, 0, *size)[rows] != part(bare(got, bars=True), 0, 0, *size)[rows]:
                raise ValueError(f"the ground turned by {turn} is not upright")
        print("PASS: the second screen turned by 90, 180 and 270 degrees shows the same bars and land, pixel by pixel")
        change("screens turn 2 0", None, (str(w), ""))

        change("screens second mirror", ("0", f" inset={(w - w2) // 2}x{(h - h2) // 2}"), ("0", ""))
        one, two = guest.capture("one"), guest.capture("two")
        left, top = (w - w2) // 2, (h - h2) // 2
        # The clock may go on between the two.
        if part(one, left, top + look.STATUS_H, w2, h2 - look.STATUS_H) != part(two, 0, look.STATUS_H, w2, h2 - look.STATUS_H):
            raise ValueError("the two screens don't show the same")
        around = part(one, 0, 0, w, top) + part(one, 0, top + h2, w, h - top - h2)
        if any(any(row) for row in around) or blank(two):
            raise ValueError("the picture is not in the middle of black")
        print("PASS: both screens show the same desktop, in the middle of the larger one")

        # The terminal's window is twice as large; its text is still sharp.
        start = guest.mark()
        guest.type("screens text 200")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        large = guest.capture("two")
        if large == two or button(large) != bar:
            raise ValueError("the text did not change, or the bars did")
        start = guest.mark()
        guest.type("halt")
        guest.wait("WOLFOS_DESKTOP_HALT", start)
        print("PASS: the windows' text is larger and the desktop went on")
    except Exception:
        print(guest.text[-6000:])
        raise
    finally:
        guest.close()


def inside(shot, width):
    """The first `width` pixels side by side of a terminal's ground: where its
    text begins."""
    w, h, data = shot
    for y in range(h):
        row = data[y * w * 3:(y + 1) * w * 3]
        at = row.find(bytes(look.TERMINAL) * width)
        if at >= 0:
            return -(-at // 3), y
    raise ValueError("no terminal")


def moved(iso, work):
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=32", "secondary-vga,id=two,vgamem_mb=32"], work)

    def button(down):
        guest.qmp.run("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
        time.sleep(0.1)

    def text(shot):
        """The first two lines a terminal shows, at 200%."""
        return part(shot, *inside(shot, 400), 480, 64)

    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        time.sleep(0.5)
        # Only WolfTerminal's window is left.
        start = guest.mark()
        guest.press("alt", "tab")
        guest.press("alt", "f4")
        guest.wait("WOLFOS_DESKTOP_WINDOW app=3 state=closed", start)

        def size(line, pattern, percent):
            start = guest.mark()
            guest.type(line)
            row = guest.wait(pattern, start)
            if row[6] != percent:
                raise ValueError(f"{line}: {row[0]}")
            guest.press("ret")
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
            return row

        size("resolution 2560x1440", FIRST, "200")
        fine = text(guest.capture("one"))
        size("resolution 1280x720", FIRST, "100")
        second = size("resolution 2 2560x1440", SECOND, "200")
        if not blank(guest.capture("two")):
            raise ValueError("the second screen should be empty")
        coarse = guest.capture("one")
        if part(coarse, *inside(coarse, 400), 480, 64) == fine:
            raise ValueError("the first screen should show the text at 100%")
        # The left Windows key moves a window by any part of it.
        key = lambda down: guest.qmp.run("input-send-event", events=[
            {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": "meta_l"}}}])
        key(True)
        button(True)
        for _ in range(int(second[5]) // 50):
            guest.move(50, 0)
        button(False)
        key(False)
        if text(guest.capture("two")) != fine:
            raise ValueError("the text of a window moved to a finer screen is not that screen's")
        left = guest.capture("one")
        between = (0, look.STATUS_H, left[0], left[1] - look.STATUS_H - look.TASKBAR_H)
        if part(left, *between) != part(bare(left), *between):
            raise ValueError("the window left something on the first screen")
        start = guest.mark()
        guest.type("halt")
        guest.wait("WOLFOS_DESKTOP_HALT", start)
        print("PASS: a window dragged from a screen at 100% to one at 200% has that one's text, pixel by pixel")
    except Exception:
        print(guest.text[-6000:])
        raise
    finally:
        guest.close()


PARTS = {"sizes": standard, "fixed": fixed, "arranged": arranged, "moved": moved}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    parser.add_argument("--part", choices=PARTS, action="append")
    args = parser.parse_args()
    if not args.iso.is_file():
        parser.error("ISO missing")
    look.ground_tool()
    with tempfile.TemporaryDirectory(prefix="wolfos-screens-") as work:
        try:
            for part_name in args.part or PARTS:
                PARTS[part_name](args.iso, Path(work))
        except (OSError, ValueError, RuntimeError, TimeoutError) as error:
            print(f"FAIL: {error}")
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
