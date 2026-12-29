#!/usr/bin/env python3
"""QEMU acceptance for changing pictures in `view` (ADR-0529).

A photograph whose camera was held upright is shown as it was seen. It is
turned, mirrored, cut with the pointer and with the arrows, made lighter and
grey, each compared with the emulated screen pixel by pixel, and each taken
back. The copy of a PNG picture is read back from the disk and has the pixels
shown; the copy of a JPEG picture is one, and shown again looks as before. The
originals on the disk are untouched. A folder is shown small, a picture chosen
there opens, and leaving a changed one asks first. Port I/O only.
"""
from __future__ import annotations

from pathlib import Path
import struct
import sys
import tempfile
import time

from pictures import read_png, write_png
from qemu_desktop_pictures_smoke import DISK_BYTES, WINDOW, changed, command, corner, crop, ended, places, shown, windows
from qemu_desktop_screens_smoke import FIRST, READY, Guest
from wolffs_image import ROOT, Volume


def pick(picture, size, at):
    """A picture of `size` whose pixel (x, y) is the one at `at(x, y)`."""
    width, _, data = picture
    out = bytearray()
    for y in range(size[1]):
        for x in range(size[0]):
            a, b = at(x, y)
            out += data[(b * width + a) * 3:][:3]
    return *size, bytes(out)


def right(picture):
    w, h, _ = picture
    return pick(picture, (h, w), lambda x, y: (y, h - 1 - x))


def left(picture):
    return right(right(right(picture)))


def mirrored(picture):
    w, h, _ = picture
    return pick(picture, (w, h), lambda x, y: (w - 1 - x, y))


def lighter(picture, light):
    return *picture[:2], bytes(max(0, min(255, value - 128 + 128 + int(light * 128 / 100))) for value in picture[2])


def grey(picture):
    data = picture[2]
    return *picture[:2], b"".join(bytes([(r * 77 + g * 150 + b * 29 + 128) >> 8]) * 3 for r, g, b in zip(data[::3], data[1::3], data[2::3]))


def noted(jpeg, number):
    """`jpeg` with a camera's note that it was held so."""
    tiff = b"MM\0*" + struct.pack(">IHHHIHHI", 8, 1, 0x112, 3, 1, number, 0, 0)
    body = b"Exif\0\0" + tiff
    return jpeg[:2] + b"\xff\xe1" + struct.pack(">H", len(body) + 2) + body + jpeg[2:]


def far(one, other):
    """The largest and the mean difference of two pictures' values."""
    apart = [abs(a - b) for a, b in zip(one[2], other[2])]
    return max(apart), sum(apart) / len(apart)


def quarters(x, y):
    """Large soft squares, unlike when turned or mirrored."""
    return bytes((40 + x, 60 + y, 200 - x // 2 if x < 60 else 90))


def run(iso, work):
    disk = work / "disk.img"
    with disk.open("wb") as image:
        image.truncate(DISK_BYTES)
    volume = Volume(disk, work)
    volume.format()
    volume.mkdir("pictures")
    samples = ROOT / "model/src/testdata"
    photo_file = noted((samples / "colour-steps.jpg").read_bytes(), 6)
    photo = right(read_png((samples / "colour-steps.png").read_bytes()))
    plain = (150, 110, b"".join(quarters(x, y) for y in range(110) for x in range(150)))
    volume.put("pictures/b-photo.jpg", photo_file)
    volume.put("pictures/a-plain.png", write_png(*plain))
    volume.put("pictures/c-broken.png", write_png(*plain)[:200])
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=64", "piix3-ide,id=ide", "ide-hd,drive=disk0,bus=ide.0"], work,
                  ["-drive", f"if=none,id=disk0,file={disk},format=raw"])
    try:
        canvas = guest.wait(FIRST, seconds=180)
        guest.wait(READY, seconds=180)
        start = guest.mark()
        command(guest, "layout us")
        guest.wait("WOLFOS_DESKTOP_COMMAND name=layout_us", start)
        corner(guest)

        def opened(path):
            start = guest.mark()
            command(guest, f"run view {path} &")
            guest.wait(WINDOW.format("Pictures"), start)
            return start

        def see(picture, *others):
            shown(guest, canvas, [picture, *others], 0, top=0)

        def saved():
            start = guest.mark()
            guest.press("s")
            return guest.wait(r"WOLFOS_APP_SAVED pid=\d+ path=(data/view/\S+) bytes=\d+", start)[1]

        opened("pictures/b-photo.jpg")
        see(photo)
        print("PASS: a photograph is shown as its camera was held")
        guest.press("e")
        see(photo)
        guest.press("r")
        see(right(photo), photo)
        guest.press("f")
        now = mirrored(right(photo))
        see(now, right(photo))
        guest.press("l")
        now = left(now)
        see(now)
        copy = saved()
        jpeg_shown = now
        # Three times back, and it is what it was.
        for _ in range(3):
            guest.press("u")
        see(photo, now)
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)
        print("PASS: it was turned both ways, mirrored, saved as a copy and taken back")

        opened("pictures/a-plain.png")
        see(plain)
        guest.press("e")
        see(plain)
        # A drag over a part of it.
        (x, y), = places(guest.capture("one"), plain, top=0)
        guest.press("c")
        area = (20, 15, 81, 61)
        for step in range(0, x + area[0], 50):
            guest.move(min(50, x + area[0] - step), 0)
        for step in range(0, y + area[1], 50):
            guest.move(0, min(50, y + area[1] - step))
        button = lambda down: guest.qmp.run("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
        button(True)
        time.sleep(.2)
        for _ in range(2):
            guest.move((area[2] - 1) // 2, (area[3] - 1) // 2)
        time.sleep(.2)
        button(False)
        part = crop(plain, area[0], area[1], area[2] - 1, area[3] - 1)
        corner(guest)
        see(part)
        # The arrows take a twentieth of a side each.
        guest.press("c")
        guest.press("right")
        guest.press("up")
        part = crop(part, 4, 0, 76, 57)
        see(part)
        guest.press("c")
        for _ in range(2):
            guest.press("bracket_right")
        see(lighter(part, 20), part)
        guest.press("g")
        part = lighter(grey(part), 20)
        see(part)
        # What is not saved is not left without a word.
        guest.press("q")
        time.sleep(1)
        see(part)
        plain_copy = saved()
        again = saved()
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)
        print("PASS: a picture was cut by a drag and by arrows, made lighter and grey")

        # All of them small; the second is chosen and opened.
        before = windows(guest)
        opened("pictures")
        changed(guest, before)
        guest.press("right")
        guest.press("ret")
        see(photo, plain)
        guest.press("t")
        guest.press("left")
        guest.press("ret")
        see(plain, photo)
        guest.press("p")
        see(photo, plain)
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)
        print("PASS: a folder was shown small, two of its pictures opened, and one followed the other by itself")

        # The copy of the photograph, as WolfOS shows it.
        opened(copy)
        time.sleep(3)
        shot = guest.capture("one")
        w, h, _ = jpeg_shown
        # In the middle of its window, where the PNG would be.
        best = None
        for y in range(60, shot[1] - h - 60):
            row = shot[2][(y * shot[0]) * 3:((y + 1) * shot[0]) * 3]
            for x in range(200, shot[0] - w - 200):
                if all(abs(row[x * 3 + n] - jpeg_shown[2][n]) < 40 for n in (0, 1, 2)) and all(abs(row[(x + w - 1) * 3 + n] - jpeg_shown[2][(w - 1) * 3 + n]) < 40 for n in (0, 1, 2)):
                    apart = far(crop(shot, x, y, w, h), jpeg_shown)[1]
                    best = apart if best is None else min(best, apart)
        # libjpeg-turbo's own copy of this one, as good, is 2.7 away.
        if best is None or best > 4:
            raise ValueError(f"the copy of the photograph looks different: {best}")
        start = guest.mark()
        guest.press("q")
        ended(guest, "view", 0, start)
    finally:
        guest.close()
    if read_png(volume.get(plain_copy)) != part:
        raise ValueError(f"{plain_copy} is not what was shown")
    if again == plain_copy or volume.get(again) != volume.get(plain_copy):
        raise ValueError(f"{again} should be the same once more")
    file = volume.get(copy)
    if file[:4] != b"\xff\xd8\xff\xe0" or file[-2:] != b"\xff\xd9":
        raise ValueError(f"{copy} is no JPEG file")
    if volume.get("pictures/b-photo.jpg") != photo_file or volume.get("pictures/a-plain.png") != write_png(*plain):
        raise ValueError("an original was changed")
    print("PASS: the copies have the pixels shown, and the originals are untouched")


def main():
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_photos_smoke.py ISO")
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-photos-") as work:
            run(Path(sys.argv[1]), Path(work))
    except (RuntimeError, TimeoutError, OSError, ValueError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
