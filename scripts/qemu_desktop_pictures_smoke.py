#!/usr/bin/env python3
"""QEMU acceptance for pictures, large windows and the calculator (ADR-0443,
ADR-0444, ADR-0456).

The emulated IDE disk's volume has a JPEG picture and a PNG picture of twelve
million pixels. The `screenshot` command and the Print Screen key save the
desktop beside them. `view` shows each in a window of its own, and a capture of
the emulated screen has the picture's pixels there: the large one as the mean
of every sixteen pixels, and its middle at its own size. At 150% the picture
saved of the screen, and the one of a window, have the screen's own pixels:
both are read back from the disk. `calc` answers a sum. Port I/O only.
"""
from __future__ import annotations

from pathlib import Path
import re
import sys
import tempfile
import time

from pictures import read_png, write_png
import desktop_look as look
from qemu_desktop_screens_smoke import FIRST, READY, Guest, whole
from wolffs_image import ROOT, Volume

DISK_BYTES = 64 << 20
KEYS = {" ": "spc", ".": "dot", "/": "slash", "-": "minus", "+": "shift equal", "*": "shift 8", "(": "shift 9",
        ")": "shift 0", "&": "shift 7", "=": "equal"}
#: The status bar ends above this row of the desktop.
STATUS = 60
SHOT = r"WOLFOS_DESKTOP_SCREENSHOT path=pictures/screenshot-(\d+)\.(bmp|png) width=(\d+) height=(\d+) bytes=(\d+)"
EXIT = r"WOLFOS_APP_EXIT name={} pid=\d+ exit=(-?\d+) .* pmm_no_leak=1"
WINDOW = r"WOLFOS_APP_WINDOW pid=\d+ handle=0x[0-9a-f]+ width=(\d+) height=(\d+) title={}"


#: The bar under a picture in `view`, and the most it shows of one.
BAR = 24
ROOM = (1024, 744)
#: The large picture: `view` shows it whole at 25%.
LARGE = (4 * ROOM[0], 4 * ROOM[1])


def large():
    """Squares of four pixels a side, all different from the next: the
    picture itself, and what is shown of it whole."""
    def square(x, y):
        return bytes((x * 5 & 255, y * 7 & 255, (x ^ y) * 3 & 255))

    small, rows = [], []
    for y in range(ROOM[1]):
        colours = [square(x, y) for x in range(ROOM[0])]
        small.append(b"".join(colours))
        rows.append(b"".join(colour * 4 for colour in colours) * 4)
    return (*LARGE, b"".join(rows)), (*ROOM, b"".join(small))


def crop(picture, left, top, width, height):
    pitch = picture[0] * 3
    rows = (picture[2][y * pitch + left * 3:y * pitch + (left + width) * 3] for y in range(top, top + height))
    return width, height, b"".join(rows)


def places(shot, picture, top=STATUS):
    """Where `picture` is in `shot`, leaving out its `top`, where the status
    bar and the pointer are."""
    width, height, data = shot
    w, h, pixels = picture
    rows = [pixels[y * w * 3:(y + 1) * w * 3] for y in range(h)]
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


def viewer(guest):
    """What view shows of its picture, away from its edges: WolfTerminal goes
    on writing beside it. Its window is the focused one, whose title bar ends
    at its right in its own colour."""
    width, height, data = guest.capture("one")
    title = bytes(look.ACTIVE) * 40
    for y in range(32, height):
        at = data[y * width * 3:(y + 1) * width * 3].find(title)
        if at >= 0:
            return crop((width, height, data), at // 3 + 60, y + 60, ROOM[0] - 120, ROOM[1] - 120)
    raise ValueError("no focused window")


def changed(guest, before, windows=windows):
    """What the screen shows once it is no longer `before`, all of it: a
    large picture appears strip by strip, and is there when three captures
    in a row are the same."""
    deadline = time.monotonic() + 60
    last, same = before, 0
    while same < 2:
        if time.monotonic() > deadline:
            raise ValueError("the picture didn't change, or never came to rest")
        now = windows(guest)
        same = same + 1 if now == last and now != before else 0
        last = now
    return last


def corner(guest):
    for _ in range(20):
        guest.move(-100, -100)


def ended(guest, name, status, start):
    row = guest.wait(EXIT.format(name), start)
    if int(row[1]) != status:
        raise ValueError(f"{name} ended {row[0]}")


def shown(guest, canvas, pictures, number, top=STATUS):
    """Wait until picture `number`, and none of the others, is on the
    screen."""
    deadline = time.monotonic() + 30
    while True:
        shot = whole(guest.capture("one"), canvas.groups())
        found = [len(places(shot, picture, top)) for picture in pictures]
        if found == [int(n == number) for n in range(len(pictures))]:
            return
        if time.monotonic() > deadline:
            raise ValueError(f"picture {number} should be shown: {found}")


def run(iso, work):
    disk = work / "disk.img"
    with disk.open("wb") as image:
        image.truncate(DISK_BYTES)
    volume = Volume(disk, work)
    volume.format()
    volume.mkdir("pictures")
    samples = ROOT / "model/src/testdata"
    volume.put("pictures/photo.jpg", (samples / "colour-steps.jpg").read_bytes())
    photo = read_png((samples / "colour-steps.png").read_bytes())
    big, small = large()
    volume.put("pictures/large.png", write_png(*big))
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=64", "piix3-ide,id=ide", "ide-hd,drive=disk0,bus=ide.0"], work,
                  ["-drive", f"if=none,id=disk0,file={disk},format=raw"])
    try:
        guest.wait(READY, seconds=180)
        for line in ("layout us",):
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
        for number, ask in ((1, lambda: command(guest, "screenshot bmp")), (2, lambda: guest.press("print"))):
            start = guest.mark()
            ask()
            shot = guest.wait(SHOT, start)
            pictures.append(whole(guest.capture("one"), canvas.groups()))
            if shot.groups()[:4] != (str(number), ("bmp", "png")[number - 1], *map(str, pictures[-1][:2])):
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
        command(guest, "run view pictures/screenshot-2.png &")
        window = guest.wait(WINDOW.format("Pictures"), start)
        if (int(window[1]), int(window[2]) - BAR) != pictures[1][:2]:
            raise ValueError(f"{window[0]} for a picture of {pictures[1][:2]}")
        # Left goes back through the folder, and Right forward again.
        shown(guest, canvas, pictures, 1)
        guest.press("left")
        shown(guest, canvas, pictures, 0)
        guest.press("left")
        shown(guest, canvas, [photo], 0, top=0)
        guest.press("right")
        shown(guest, canvas, pictures, 0)
        print("PASS: view shows each picture's {}x{} pixels".format(*pictures[0][:2]))
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)

        # A picture far larger than a program's memory, whole and in part.
        start = guest.mark()
        command(guest, "run view pictures/large.png &")
        window = guest.wait(WINDOW.format("Pictures"), start)
        if (int(window[1]), int(window[2])) != (ROOM[0], ROOM[1] + BAR):
            raise ValueError(f"{window[0]} for a picture of {LARGE}")
        middle = crop(big, (LARGE[0] - ROOM[0]) // 2, (LARGE[1] - ROOM[1]) // 2, *ROOM)
        shown(guest, canvas, [small, middle], 0, top=0)
        guest.press("1")
        shown(guest, canvas, [small, middle], 1, top=0)
        guest.press("right")
        shown(guest, canvas, [crop(big, (LARGE[0] - ROOM[0]) // 2 + 64, (LARGE[1] - ROOM[1]) // 2, *ROOM)], 0, top=0)
        guest.press("0")
        shown(guest, canvas, [small, middle], 0, top=0)
        # The wheel over the picture does what its keys do. The pointer, which
        # is in the pictures compared, waits over it.
        for _ in range(8):
            guest.move(100, 50)
        fits = viewer(guest)
        guest.press("equal")
        larger = changed(guest, fits, viewer)
        guest.press("0")
        changed(guest, larger, viewer)
        guest.wheel(-1)
        if changed(guest, fits, viewer) != larger:
            raise ValueError("the wheel should show the picture as large as the key does")
        guest.wheel(1)
        if changed(guest, larger, viewer) != fits:
            raise ValueError("the wheel should show the picture whole again")
        print("PASS: the wheel makes the picture under the pointer larger, and smaller again")
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)
        print("PASS: view shows a picture of {}x{} whole, in part and moved".format(*LARGE))

        # The screen's own pixels, whatever the scale.
        start = guest.mark()
        command(guest, "scale 150")
        guest.wait(FIRST, start)
        corner(guest)
        screen = guest.capture("one")
        for number, keys, size in ((3, ("print",), screen[:2]), (4, ("alt", "print"), None)):
            start = guest.mark()
            guest.press(*keys)
            shot = guest.wait(SHOT, start)
            if shot[1] != str(number) or size and (int(shot[3]), int(shot[4])) != size:
                raise ValueError(f"wrong picture: {shot[0]} of a screen of {screen[:2]}")
            # Its notice goes before the next.
            time.sleep(4)
        # And a picture in a window has them too.
        start = guest.mark()
        command(guest, "run view pictures/photo.jpg &")
        guest.wait(WINDOW.format("Pictures"), start)
        deadline = time.monotonic() + 30
        while len(places(guest.capture("one"), photo, top=0)) != 1:
            if time.monotonic() > deadline:
                raise ValueError("a picture at 150% should have the screen's own pixels")
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)
        start = guest.mark()
        command(guest, "scale 100")
        guest.wait(FIRST, start)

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
    saved = read_png(volume.get("pictures/screenshot-3.png"))
    under = STATUS * 3 // 2
    if saved[:2] != screen[:2] or crop(saved, 0, under, saved[0], saved[1] - under) != crop(screen, 0, under, screen[0], screen[1] - under):
        raise ValueError("the saved screen is not the one captured")
    part = read_png(volume.get("pictures/screenshot-4.png"))
    if part[0] >= screen[0] or len(places(screen, part, top=0)) != 1:
        raise ValueError(f"the saved window of {part[:2]} is not on the captured screen")
    print("PASS: at 150% a saved screen of {}x{} and a window of {}x{} have the screen's own pixels".format(*saved[:2], *part[:2]))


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
