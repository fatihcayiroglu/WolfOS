#!/usr/bin/env python3
"""Write text in scripts the keyboard has no keys for, and read it from the
disk (ADR-0451, ADR-0452, ADR-0454).

On a WolfFS disk: files named 你好, 한글, 日本語, привет and مرحبا by typing
their names in WolfTerminal with the input methods and layouts, and a file
written in WolfEditor in five scripts, with letters taken back, cut and
pasted. What is on the disk afterwards is compared byte for byte."""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import time

import desktop_look as look
from qemu_desktop_pictures_smoke import command
from qemu_desktop_screens_smoke import READY, Guest
from wolffs_image import Volume

DISK_BYTES = 16 * 1024 * 1024
#: A layout, the keys typed under it, and the name they write.
NAMES = [("zh", "nihao spc", "你好"), ("ko", "gksrmf spc", "한글"), ("ja", "nihongo spc ret", "日本語"),
         ("ru", "ghbdtn", "привет"), ("ar", "lvpfh", "مرحبا")]
#: Written one after another in WolfEditor, a line each. In Korean a blank
#: ends the word and is written too.
EDITED = "你好\n한글 \n日本語\nпривет\nمرحبا مرحبا\n"


def keys(text):
    """Letters one by one; words between blanks that name a key as it."""
    out = []
    for word in text.split(" "):
        out += [word] if word in ("spc", "ret", "left", "backspace", "end", "home") else list(word)
    return out


def arrow_rows(pixels, width, tip):
    """How many rows down from its tip the pointer's fill is met in the
    column of the tip or the next ones."""
    rows = 0
    for y in range(tip[1], tip[1] + 60):
        at = 3 * (y * width + tip[0])
        if bytes([255] * 3) in [pixels[at + 3 * n:at + 3 * n + 3] for n in range(22)]:
            rows = y - tip[1] + 1
    return rows


def other(guest):
    """Left GUI and Space: the other of the last two layouts."""
    guest.press("meta_l", "spc")


def run(iso, work):
    disk = work / "disk.img"
    with disk.open("wb") as image:
        image.truncate(DISK_BYTES)
    volume = Volume(disk, work)
    volume.format()
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=32", "piix3-ide,id=ide", "ide-hd,drive=disk0,bus=ide.0"], work,
                  ["-drive", f"if=none,id=disk0,file={disk},format=raw"])

    def layout(code):
        """US, then `code` as the other one."""
        start = guest.mark()
        command(guest, f"layout {code}")
        guest.wait(f"WOLFOS_DESKTOP_LAYOUT name={code}", start)
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)

    def type_keys(text):
        for name in keys(text):
            guest.press(name)

    try:
        guest.wait(READY, seconds=180)
        time.sleep(0.5)
        # Without WolfMonitor's window Alt+Tab goes between two.
        start = guest.mark()
        guest.press("alt", "tab")
        guest.press("alt", "f4")
        guest.wait("WOLFOS_DESKTOP_WINDOW app=3 state=closed", start)
        command(guest, "layout us")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
        for code, typed, name in NAMES:
            layout(code)
            other(guest)
            for letter in "touch":
                guest.press(letter)
            guest.press("spc")
            other(guest)
            type_keys(typed)
            other(guest)
            start = guest.mark()
            guest.press("ret")
            guest.wait("WOLFOS_DESKTOP_FILES_CHANGED", start)
            print(f"PASS: {name} was written with the {code} layout and a file made")

        # Sticky keys, high contrast and the pointer's size (ADR-0458).
        for line in ("access sticky on", "access contrast on", "access pointer 200"):
            start = guest.mark()
            command(guest, line)
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
        for letter in keys("touch spc"):
            guest.press(letter)
        guest.press("shift")
        start = guest.mark()
        for letter in ("a", "b", "ret"):
            guest.press(letter)
        guest.wait("WOLFOS_DESKTOP_FILES_CHANGED", start)
        time.sleep(0.5)
        width, height, pixels = guest.capture("one")
        # Below WolfTerminal, left of the middle: the desktop's ground.
        at = 3 * (width * (height - look.TASKBAR_H - 4) + 40)
        if pixels[at:at + 3] != bytes(3):
            raise ValueError(f"the desktop is {pixels[at:at + 3].hex()} in high contrast")
        rows = arrow_rows(pixels, width, (width // 2, height // 2))
        if not 28 <= rows <= 34:
            raise ValueError(f"the pointer is {rows} rows high at twice its size of 17")
        for line in ("access sticky off", "access contrast off", "access pointer 100"):
            start = guest.mark()
            command(guest, line)
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
        print("PASS: Shift let go before the next key wrote Ab, the desktop turned black, and the pointer twice as large")

        # The light theme and back (ADR-0496).
        for name, want in (("light", look.DAY), ("dark", look.NIGHT)):
            start = guest.mark()
            command(guest, f"access theme {name}")
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
            time.sleep(0.5)
            width, height, pixels = guest.capture("one")
            at = 3 * (width * (height - look.TASKBAR_H - 4) + 40)
            bar = 3 * (width * (height - 4) + width // 2)
            # The land, and the taskbar over it, through which a little of it is seen.
            glass = look.between(tuple(pixels[at:at + 3]), want["bar"], look.GLASS)
            if not look.near(tuple(pixels[bar:bar + 3]), glass, 8) or (sum(pixels[at:at + 3]) > 3 * 128) != (name == "light"):
                raise ValueError(f"the desktop is {pixels[at:at + 3].hex()} with {pixels[bar:bar + 3].hex()} below it in the {name} theme")
        print("PASS: the light theme was light, and the dark one as before")

        command(guest, "edit text")
        for code, typed, _ in NAMES:
            # The editor has the focus: the layout is chosen in the terminal.
            guest.press("alt", "tab")
            layout(code)
            guest.press("alt", "tab")
            type_keys(typed)
            if code == "ru":
                # A letter taken back and written again.
                type_keys("backspace n")
            if code == "ar":
                # Select the word, copy it, and paste it after a blank.
                guest.press("shift", "home")
                guest.press("ctrl", "c")
                type_keys("end spc")
                guest.press("ctrl", "v")
            guest.press("ret")
            guest.press("alt", "tab")
            other(guest)
            guest.press("alt", "tab")
        start = guest.mark()
        guest.press("ctrl", "s")
        guest.wait("WOLFOS_DESKTOP_FILES_CHANGED", start)
    finally:
        guest.close()
    for name in [name for _, _, name in NAMES] + ["Ab"]:
        if volume.get(name) != b"":
            raise ValueError(f"{name} is not empty")
    text = volume.get("text").decode()
    if text != EDITED:
        raise ValueError(f"WolfEditor saved {text!r}")
    print("PASS: the disk has the names, and the text of five scripts as it was written in WolfEditor")


def main():
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_writing_smoke.py ISO")
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-writing-") as work:
            run(Path(sys.argv[1]), Path(work))
    except (RuntimeError, TimeoutError, OSError, ValueError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
