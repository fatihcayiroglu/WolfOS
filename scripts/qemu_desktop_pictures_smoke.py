#!/usr/bin/env python3
"""QEMU acceptance for pictures, large windows and the calculator (ADR-0443,
ADR-0444).

On a blank emulated IDE disk the `screenshot` command and the Print Screen key
save the desktop. `view` shows the second picture in a window of its own, and a
capture of the emulated screen has the picture's pixels there. Right shows the
next picture in the folder, and `calc` answers a sum. Port I/O only.
"""
from __future__ import annotations

from pathlib import Path
import re
import sys
import tempfile
import time

from qemu_desktop_screens_smoke import FIRST, READY, Guest, whole

DISK_BYTES = 64 << 20
KEYS = {" ": "spc", ".": "dot", "/": "slash", "-": "minus", "+": "shift equal", "*": "shift 8", "(": "shift 9",
        ")": "shift 0", "&": "shift 7", "=": "equal"}
#: The status bar ends above this row of the desktop.
STATUS = 60
SHOT = r"WOLFOS_DESKTOP_SCREENSHOT path=pictures/screenshot-(\d+)\.bmp width=(\d+) height=(\d+) bits=(\d+) bytes=(\d+)"
EXIT = r"WOLFOS_APP_EXIT name={} pid=\d+ exit=(-?\d+) .* pmm_no_leak=1"
WINDOW = r"WOLFOS_APP_WINDOW pid=\d+ handle=0x[0-9a-f]+ width=(\d+) height=(\d+) title={}"


def places(shot, picture):
    """Where `picture` is in `shot`, leaving out its top, where the status
    bar and the pointer are."""
    width, height, data = shot
    w, h, pixels = picture
    rows = [pixels[y * w * 3:(y + 1) * w * 3] for y in range(h)]
    top = STATUS
    # The row with the most kinds of bytes is found in the fewest places.
    probe = max(range(top, h), key=lambda y: len(set(rows[y])))
    found = []
    for y in range(probe, height - h + probe + 1):
        line = data[y * width * 3:(y + 1) * width * 3]
        at = line.find(rows[probe])
        while at >= 0:
            starts = ((y - probe + row) * width * 3 + at for row in range(top, h))
            if at % 3 == 0 and all(data[s:s + w * 3] == row for s, row in zip(starts, rows[top:])):
                found.append((at // 3, y - probe))
            at = line.find(rows[probe], at + 1)
    return found


def command(guest, line):
    """`line` and Enter on a US keyboard."""
    for letter in line:
        guest.press(*KEYS.get(letter, letter).split())
    guest.press("ret")


def windows(guest):
    """The screen below the status bar, whose clock goes on."""
    width, _, data = guest.capture("one")
    return data[STATUS * width * 3:]


def corner(guest):
    for _ in range(20):
        guest.move(-100, -100)


def ended(guest, name, status, start):
    row = guest.wait(EXIT.format(name), start)
    if int(row[1]) != status:
        raise ValueError(f"{name} ended {row[0]}")


def run(iso, work):
    disk = work / "disk.img"
    with disk.open("wb") as image:
        image.truncate(DISK_BYTES)
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=64", "piix3-ide,id=ide", "ide-hd,drive=disk0,bus=ide.0"], work,
                  ["-drive", f"if=none,id=disk0,file={disk},format=raw"])
    try:
        guest.wait(READY, seconds=180)
        for line in ("layout us", "disk format", "layout us"):
            start = guest.mark()
            command(guest, line)
            guest.wait("WOLFOS_DESKTOP_COMMAND name=" + line.replace(" ", "_"), start)
        time.sleep(0.5)

        # WolfMonitor's counts never rest: it is closed. The pointer isn't in
        # the picture: it waits in the corner, beside the status bar.
        guest.press("alt", "tab")
        guest.press("alt", "f4")
        guest.wait("WOLFOS_DESKTOP_WINDOW app=3 state=closed", start)
        corner(guest)

        # A desktop that fits in a program's window whole.
        start = guest.mark()
        command(guest, "resolution 800x600")
        canvas = guest.wait(FIRST, start)
        guest.press("ret")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
        corner(guest)
        pictures = []
        for number, ask in ((1, lambda: command(guest, "screenshot")), (2, lambda: guest.press("print"))):
            start = guest.mark()
            ask()
            shot = guest.wait(SHOT, start)
            pictures.append(whole(guest.capture("one"), canvas.groups()))
            if tuple(map(int, shot.groups()[:4])) != (number, *pictures[-1][:2], 24):
                raise ValueError(f"wrong picture: {shot[0]} of a desktop of {pictures[-1][:2]}")
            if number == 1:
                # So that the two differ.
                command(guest, "echo another")
                time.sleep(0.5)
        print("PASS: the command and the key saved the {}x{} desktop".format(*pictures[0][:2]))

        # A screen with room for the whole picture.
        start = guest.mark()
        command(guest, "resolution 1920x1080")
        guest.wait(FIRST, start)
        guest.press("ret")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
        # One pixel of the desktop to one of the screen.
        start = guest.mark()
        command(guest, "scale 100")
        canvas = guest.wait(FIRST, start)
        corner(guest)
        start = guest.mark()
        command(guest, "run view pictures/screenshot-2.bmp &")
        window = guest.wait(WINDOW.format("Pictures"), start)
        if (int(window[1]), int(window[2])) != pictures[1][:2]:
            raise ValueError(f"{window[0]} for a picture of {pictures[1][:2]}")
        # Right goes on to the other picture and round again.
        for number in (2, 1, 2):
            deadline = time.monotonic() + 20
            while True:
                shot = whole(guest.capture("one"), canvas.groups())
                found = [len(places(shot, picture)) for picture in pictures]
                if found == [int(number == 1), int(number == 2)]:
                    break
                if time.monotonic() > deadline:
                    raise ValueError(f"picture {number} should be shown: {found}")
            guest.press("right")
        print("PASS: view shows each picture's {}x{} pixels".format(*pictures[0][:2]))
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)

        start = guest.mark()
        command(guest, "run calc 0.1+0.2*(3-1)")
        ended(guest, "calc", 0, start)
        start = guest.mark()
        command(guest, "run calc 1/0")
        ended(guest, "calc", 1, start)
        print("PASS: calc answers a sum and refuses to divide by zero")

        # Its window: the answer to 7*6 looks like 42 typed.
        start = guest.mark()
        command(guest, "run calc &")
        guest.wait(WINDOW.format("Calculator"), start)
        blank = windows(guest)
        for letter in "7*6":
            guest.press(*KEYS.get(letter, letter).split())
        typed = windows(guest)
        guest.press("ret")
        answered = windows(guest)
        guest.press("esc")
        for letter in "42":
            guest.press(letter)
        if len({blank, typed, answered}) != 3 or windows(guest) != answered:
            raise ValueError("the calculator's window doesn't show 42 for 7*6")
        start = guest.mark()
        guest.press("alt", "f4")
        ended(guest, "calc", 0, start)
        print("PASS: the calculator's window shows its answer")
    finally:
        guest.close()


def main():
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_pictures_smoke.py ISO")
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-pictures-") as work:
            run(Path(sys.argv[1]), Path(work))
    except (RuntimeError, TimeoutError, OSError, ValueError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
