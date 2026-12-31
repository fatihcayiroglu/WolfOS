#!/usr/bin/env python3
"""QEMU acceptance for getting around the desktop and for what helps to see
and use it (ADR-0460), on the normal ISO.

- Commands open WolfSettings, WolfFiles, WolfMonitor and WolfEditor, and Tab
  completes a file's name.
- Magnified to 150, 200, 300 and 400%, the screen shows part of the desktop as
  a screen with as many more pixels has it, letters drawn anew, and all is back
  once it is off. The lens and the strip show the same.
- At every magnification from 100 to 800%, on the whole screen, in the lens and
  in the strip, a click lands on the calculator's key it is on.
- The screen reader's line shows each letter that is typed.
- The calculator, a Ring 3 program, is used with the mouse at every interface
  scale from 75% to 400%: each click lands on the key it is on, and the answer
  looks as one that was typed. Once more with the number pad for a mouse.
- Without a mouse, Tab, the arrows and Enter use its keys, and `access tree`
  answers.
- With a second screen at another scale, turned every way, only the screen in
  use is magnified, and a click there lands where it looks to.
- What was chosen is there after the machine is started again, from its disk.

Port I/O only; emulator evidence, no physical screen or keyboard."""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import time

import desktop_look as look
from qemu_desktop_pictures_smoke import KEYS, STATUS, command, crop, ended, places
from qemu_desktop_screens_smoke import FIRST, READY, SECOND, Guest, size_of, upright, whole
from wolffs_image import Volume

#: What `kernel/src/terminal_window.rs` calls the applications.
MONITOR, SETTINGS, FILES, EDITOR, PROGRAM = 3, 4, 7, 8, 9
#: `user/apps/calc.rs`: its window's size, its keys and the colour of "=".
CALC = (232, 346)
CALC_KEYS = "C()/789*456-123+0.%="
CALC_TOP, CALC_GAP = 92, 6
EQUALS = b"\xf5\xa7\x42"
BAR = look.TASKBAR_H
# The screen reader's line: two rows of letters twice as large as others.
CELL = look.TIGHT
CAPTION = 2 * 2 * CELL[1] + 2 * look.MENU_MARGIN
SMALL = (75, 100, 125, 150)
LARGE = (175, 200, 250, 300, 400)
ZOOMS = (100, 150, 200, 300, 400, 600, 800)
DISK_BYTES = 16 * 1024 * 1024


def key_place(key):
    """The middle of a key of the calculator, in its window."""
    n = CALC_KEYS.index(key)
    width, height = (CALC[0] - CALC_GAP) // 4, (CALC[1] - CALC_TOP - CALC_GAP) // 5
    return (CALC_GAP + n % 4 * width + (width - CALC_GAP) // 2,
            CALC_TOP + CALC_GAP + n // 4 * height + (height - CALC_GAP) // 2)


def doubled(picture, times):
    """`picture` with each of its pixels `times` wide and high."""
    width, height, data = picture
    rows = []
    for y in range(height):
        row = data[y * width * 3:(y + 1) * width * 3]
        rows.append(b"".join(row[i:i + 3] * times for i in range(0, len(row), 3)) * times)
    return width * times, height * times, b"".join(rows)


def extent(shot, colour):
    """The smallest box with every pixel of `colour` in it."""
    width, height, data = shot
    left, top, right, bottom = width, height, 0, 0
    for y in range(height):
        row = data[y * width * 3:(y + 1) * width * 3]
        at = row.find(colour)
        while at >= 0 and at % 3:
            at = row.find(colour, at + 1)
        if at < 0:
            continue
        end = row.rfind(colour)
        while end % 3:
            end = row.rfind(colour, 0, end + 2)
        left, right = min(left, at // 3), max(right, end // 3 + 1)
        top, bottom = min(top, y), y + 1
    if right <= left:
        raise ValueError(f"no pixel of {colour.hex()}")
    return left, top, right, bottom


def window_corner(shot, percent):
    """Where the calculator's window is on the canvas, by its "=" key."""
    left, top, right, bottom = extent(shot, EQUALS)
    x, y = key_place("=")
    return (round((left + right) / 2 * 100 / percent) - x, round((top + bottom) / 2 * 100 / percent) - y)


def corner(guest, far=4800):
    """The pointer to the top left, wherever it was up to `far` from it."""
    for _ in range(-(-far // 120)):
        guest.move(-120, -120)


def go(guest, x, y):
    """The pointer from the top left to a place on the canvas."""
    while x or y:
        dx, dy = min(x, 100), min(y, 100)
        guest.move(dx, dy)
        x, y = x - dx, y - dy


def click(guest):
    for down in (True, False):
        guest.qmp.run("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
        time.sleep(0.12)


def run_line(guest, line, name):
    start = guest.mark()
    command(guest, line)
    guest.wait(f"WOLFOS_DESKTOP_COMMAND name={name}\r?\n", start)
    return start


def applications(guest):
    for line, app in (("settings", SETTINGS), ("files docs", FILES), ("open editor", EDITOR)):
        start = run_line(guest, line, "open")
        guest.wait(f"WOLFOS_DESKTOP_WINDOW app={app} state=open\r?\n", start)
        guest.press("meta_l", "1")
        time.sleep(0.3)
    # Closed by keys, opened by its command.
    start = guest.mark()
    guest.press("meta_l", "2")
    time.sleep(0.3)
    guest.press("alt", "f4")
    guest.wait(f"WOLFOS_DESKTOP_WINDOW app={MONITOR} state=closed\r?\n", start)
    guest.press("meta_l", "1")
    start = run_line(guest, "open monitor", "open")
    guest.wait(f"WOLFOS_DESKTOP_WINDOW app={MONITOR} state=open\r?\n", start)
    guest.press("meta_l", "1")
    # A name finished by Tab: the file, in WolfEditor.
    start = guest.mark()
    for letter in "open docs/rea":
        guest.press(*KEYS.get(letter, letter).split())
    guest.press("tab")
    guest.press("ret")
    guest.wait("WOLFOS_DESKTOP_COMMAND name=open\r?\n", start)
    # WolfEditor saves what it has open, by name.
    time.sleep(0.5)
    for keys in (("x",), ("ctrl", "s")):
        guest.press(*keys)
    guest.wait(r"WOLFOS_DESKTOP_EDITOR_SAVED path=docs/readme\.txt ", start)
    for number in ("3", "4", "5"):
        guest.press("meta_l", number)
        time.sleep(0.2)
        guest.press("alt", "f4")
        time.sleep(0.2)
    guest.press("meta_l", "1")
    print("PASS: commands opened WolfSettings, WolfFiles, WolfMonitor and WolfEditor; Tab named the file it then opened")


def screen_of(guest, size, percent):
    """The first screen at `size` and `percent`, the terminal cleared."""
    start = guest.mark()
    command(guest, f"resolution {size}")
    guest.wait(FIRST, start)
    guest.press("ret")
    guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
    if not any(row[5] == str(percent) for row in list(FIRST.finditer(guest.text, start))[-1:]):
        start = guest.mark()
        command(guest, f"scale {percent}")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
    run_line(guest, "clear", "clear")
    row = list(FIRST.finditer(guest.text))[-1].groups()
    if (row[1], row[5]) != (size, str(percent)):
        raise ValueError(f"{row} for {size} at {percent}%")
    corner(guest)
    return row


def fine_places(fine, part):
    """Where `part` is in the finer picture of the desktop: once."""
    found = places(fine, part, top=0)
    if len(found) != 1:
        raise ValueError(f"the magnified part is at {found} of the finer desktop")
    return found[0]


def magnifier(guest):
    # The same canvas on a screen with more pixels each way is what the
    # magnifier is to show a part of: letters drawn anew, not blown up.
    # Without WolfMonitor, whose numbers change.
    start = guest.mark()
    guest.press("meta_l", "2")
    time.sleep(0.3)
    guest.press("alt", "f4")
    guest.wait(f"WOLFOS_DESKTOP_WINDOW app={MONITOR} state=closed\r?\n", start)
    guest.press("meta_l", "1")
    # As large as the screen, the terminal is at one place on all of them.
    guest.press("meta_l", "up")
    finer = {}
    for size, percent in (("1920x1080", 150), ("2560x1440", 200), ("3840x2160", 300), ("5120x2880", 400)):
        row = screen_of(guest, size, percent)
        run_line(guest, "layouts", "layouts")
        finer[percent] = whole(guest.capture("one"), row)
    row = screen_of(guest, "1280x720", 100)
    run_line(guest, "layouts", "layouts")
    before = whole(guest.capture("one"), row)
    for zoom, fine in finer.items():
        guest.press("meta_l", "equal")
        seen = whole(guest.capture("one"), row)
        # Without the status bar, whose numbers change.
        skip = -(-STATUS * zoom // 100)
        part = crop(seen, 0, skip, seen[0], seen[1] - skip)
        print(f"PASS: magnified to {zoom}%, {part[0]}x{part[1]} pixels were those of a screen as fine, from {fine_places(fine, part)}")
    for _ in finer:
        guest.press("meta_l", "minus")
    after = whole(guest.capture("one"), row)
    shown = (0, STATUS, 1280, 720 - STATUS)
    if crop(after, *shown) != crop(before, *shown):
        raise ValueError("the desktop is not as before without the magnifier")
    # With the pointer near the top left the lens is there and the strip, a
    # third of the screen, at the bottom.
    for part, top in (("lens", 0), ("strip", 480)):
        run_line(guest, f"access magnify {part}", "access")
        run_line(guest, "clear", "clear")
        run_line(guest, "layouts", "layouts")
        for _ in range(3):
            guest.press("meta_l", "equal")
        corner(guest)
        go(guest, 200, 100)
        # Inside its rim, away from the pointer that it shows too.
        inner = crop(whole(guest.capture("one"), row), 4, top + 4, 180, 90)
        if len({inner[2][at:at + 3] for at in range(0, len(inner[2]), 3)}) < 2:
            raise ValueError(f"the {part} shows nothing")
        print(f"PASS: the {part} had the pixels of a screen three times as fine, from {fine_places(finer[300], inner)}")
        for _ in range(3):
            guest.press("meta_l", "minus")
    run_line(guest, "access magnify screen", "access")
    guest.press("meta_l", "down")
    return row


def reader(guest, row):
    run_line(guest, "access reader on", "access")
    looks = {}
    for letter in "wolfw":
        guest.press(letter)
        shot = whole(guest.capture("one"), row)
        width, height, _ = shot
        top = height - BAR - CAPTION + 4
        # What is behind it is seen a little; letters are far lighter.
        empty = lambda part: all(look.near(tuple(part[at:at + 3]), look.NIGHT["bar"], 40) for at in range(0, len(part), 3))
        rest = crop(shot, 4 + 2 * CELL[0], top, width - 4 - 2 * CELL[0], 2 * CELL[1])[2]
        if not empty(rest):
            raise ValueError("the screen reader's line has more than the letter typed")
        said = crop(shot, 4, top, 2 * CELL[0], 2 * CELL[1])[2]
        if empty(said) or looks.setdefault(letter, said) != said:
            raise ValueError(f"the screen reader's line doesn't have {letter!r}")
    if len(set(looks.values())) != 4:
        raise ValueError("the screen reader's line has the same for two letters")
    for _ in range(5):
        guest.press("backspace")
    run_line(guest, "access reader off", "access")
    print("PASS: the screen reader's line had each letter as it was typed, and nothing else")


def calculator(guest):
    """The keyboard to the calculator, over the terminal."""
    for _ in range(6):
        start = guest.mark()
        guest.press("alt", "tab")
        if guest.wait(r"WOLFOS_DESKTOP_FOCUS window=(\d+)\r?\n", start).group(1) == str(PROGRAM):
            time.sleep(0.3)
            return
    raise ValueError("Alt+Tab does not come to the calculator")


def calculate(guest, row, percent, pad=False, zoom=100, where="screen"):
    """Click 7*6= on the calculator and compare with the same typed."""
    corner(guest)
    x0, y0 = window_corner(whole(guest.capture("one"), row), percent)
    blank = guest.capture("one")
    steps = ZOOMS.index(zoom)
    for _ in range(steps):
        guest.press("meta_l", "equal")
    for key in "C7*6=":
        x, y = key_place(key)
        # Magnified, the pointer goes as far on the screen as ever.
        far = zoom if where == "screen" else 100
        corner(guest, 720 * far // 100)
        go(guest, (x0 + x) * far // 100, (y0 + y) * far // 100)
        if pad:
            guest.press("kp_5")
        else:
            click(guest)
    corner(guest)
    for _ in range(steps):
        guest.press("meta_l", "minus")
    clicked = guest.capture("one")
    guest.press("esc")
    cleared = guest.capture("one")
    for keys in ("7", "shift 8", "6", "ret"):
        guest.press(*keys.split())
    typed = guest.capture("one")
    left, top = (round(at * percent / 100) for at in (x0, y0))
    width, height = (at * percent // 100 for at in CALC)
    looks = [crop(shot, left, top, width, height) for shot in (blank, clicked, cleared, typed)]
    if looks[1] != looks[3] or looks[1] == looks[2]:
        raise ValueError(f"clicks at {percent}% did not do what the keys do")
    guest.press("esc")


def programs(guest, first):
    row = first
    start = guest.mark()
    command(guest, "run calc &")
    guest.wait(rf"WOLFOS_APP_WINDOW pid=\d+ handle=0x[0-9a-f]+ width={CALC[0]} height={CALC[1]} title=Calculator", start)
    time.sleep(0.5)
    done = []
    for screen, scales in ((None, SMALL), ("3840x2160", LARGE)):
        if screen:
            guest.press("meta_l", "1")
            start = guest.mark()
            command(guest, f"resolution {screen}")
            guest.wait(FIRST, start)
            guest.press("ret")
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        for percent in scales:
            guest.press("meta_l", "1")
            start = guest.mark()
            command(guest, f"scale {percent}")
            guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
            changed = list(FIRST.finditer(guest.text, start))
            row = changed[-1].groups() if changed else row
            if int(row[5]) != percent:
                raise ValueError(f"{row} for {percent}%")
            # The calculator over the terminal again.
            calculator(guest)
            calculate(guest, row, percent)
            done.append(percent)
    print("PASS: the calculator's keys were where they looked to be at " + ", ".join(f"{n}%" for n in done))
    guest.press("meta_l", "1")
    run_line(guest, "access keys on", "access")
    calculator(guest)
    calculate(guest, row, percent, pad=True)
    guest.press("meta_l", "1")
    run_line(guest, "access keys off", "access")
    print("PASS: the number pad pressed them too")

    # Magnified, each click still lands where it looks to.
    row = screen_of(guest, "1280x720", 100)
    for where in ("screen", "lens", "strip"):
        run_line(guest, f"access magnify {where}", "access")
        calculator(guest)
        for zoom in ZOOMS[1:]:
            calculate(guest, row, 100, zoom=zoom, where=where)
        guest.press("meta_l", "1")
        print(f"PASS: magnified on the {where} from {ZOOMS[1]} to {ZOOMS[-1]}% they were where they looked to be")
    run_line(guest, "access magnify screen", "access")
    for size, percent, zoom in (("640x480", 100, 800), ("7680x4320", 400, 200)):
        guest.press("meta_l", "1")
        row = screen_of(guest, size, percent)
        calculator(guest)
        for zoom in (100, zoom):
            calculate(guest, row, percent, zoom=zoom)
        print(f"PASS: so they were on {size} at {percent}%, magnified to {zoom}% too")
    guest.press("meta_l", "1")
    row = screen_of(guest, "1280x720", 100)

    # Without a mouse: Tab to C, then by the arrows.
    calculator(guest)
    corner(guest)
    guest.press("esc")
    for keys in ("7", "shift 8", "6", "ret"):
        guest.press(*keys.split())
    shot = whole(guest.capture("one"), row)
    # What the calculator shows above its keys.
    x, y = window_corner(shot, 100)
    answer = lambda shot: crop(shot, x, y, CALC[0], CALC_TOP)
    typed = answer(shot)
    guest.press("esc")
    empty = whole(guest.capture("one"), row)
    for key in ("tab", "down", "ret", "right", "right", "right", "ret", "left", "down", "ret", "right", "down", "down", "spc"):
        guest.press(key)
    if answer(empty) == typed or answer(whole(guest.capture("one"), row)) != typed:
        raise ValueError("the keyboard's way to the calculator's keys gave another answer")
    # Typing goes back to the sum, a new one now: no key is marked then.
    guest.press("0")
    guest.press("backspace")
    window = lambda shot: crop(shot, x, y, *CALC)
    if window(whole(guest.capture("one"), row)) != window(empty):
        raise ValueError("a key of the calculator is still marked, or its sum is not gone")
    guest.press("meta_l", "1")
    run_line(guest, "access tree", "access")
    print("PASS: Tab, the arrows, Enter and Space used the calculator's keys")
    calculator(guest)
    start = guest.mark()
    guest.press("alt", "f4")
    ended(guest, "calc", 0, start)


def screens(iso, work):
    """Two screens, each at its own scale, the bars on the second, turned."""
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=32", "secondary-vga,id=two,vgamem_mb=32"], work)

    def change(line, pattern=None):
        start = guest.mark()
        guest.type(line)
        row = guest.wait(pattern, start).groups() if pattern else None
        guest.press("ret")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        return row

    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        # WolfMonitor counts each key's interrupts: it is no part of this.
        start = guest.mark()
        guest.press("meta_l", "2")
        guest.wait("WOLFOS_DESKTOP_FOCUS window=3", start)
        guest.press("alt", "f4")
        guest.wait("WOLFOS_DESKTOP_WINDOW app=3 state=closed", start)
        guest.press("meta_l", "1")
        change("scale 1 150")
        change("screens primary 2")
        for turn in (0, 90, 180, 270):
            if turn:
                change(f"screens turn 2 {turn}")
            row = change("resolution 2 2560x1440", SECOND)
            asked = row[5] != "200"
            if asked:
                row = change("scale 2 200", SECOND)
            canvas = row[2:4]
            width, height, left = (int(at) for at in row[2:5])
            # On the launcher's button's far end, in the second screen's
            # corner, both times: the button lights up under the pointer.
            corner(guest)
            go(guest, left + width - 6, 0)
            go(guest, 0, height - 8)
            fine = upright(whole(guest.capture("two"), row), turn)
            if asked:
                change("scale 2 auto", SECOND)
            row = change("resolution 2 1280x720", SECOND)
            if row[2:4] != canvas or row[5] != "100":
                raise ValueError(f"{row} has not the canvas {canvas}")
            width, height, left = (int(at) for at in row[2:5])
            guest.type("clear")
            corner(guest)
            go(guest, left + width - 6, 0)
            go(guest, 0, height - 8)
            # Without the status bar, whose numbers change.
            below = lambda: crop(upright(guest.capture("two"), turn), 0, STATUS, width, height - STATUS)
            one, plain = guest.capture("one"), below()
            for _ in range(2):
                guest.press("meta_l", "equal")
            seen = upright(whole(guest.capture("two"), row), turn)
            # What is magnified ends with the taskbar; left of the pointer.
            strip = crop(seen, 0, seen[1] - 2 * BAR, seen[0] - 2 * 8, 2 * BAR)
            if len({strip[2][at:at + 3] for at in range(0, len(strip[2]), 3)}) < 3:
                raise ValueError("the magnified taskbar shows nothing")
            fine_places(fine, strip)
            if guest.capture("one") != one:
                raise ValueError("the screen without the pointer changed")
            start = guest.mark()
            click(guest)
            guest.wait("WOLFOS_DESKTOP_LAUNCHER state=open", start)
            guest.press("esc")
            guest.wait("WOLFOS_DESKTOP_LAUNCHER state=closed", start)
            for _ in range(2):
                guest.press("meta_l", "minus")
            if below() != plain:
                raise ValueError("the second screen is not as before without the magnifier")
        print("PASS: beside a screen at 150%, one turned by 0, 90, 180 and 270 degrees was magnified alone, "
              "with the pixels of a finer one, and clicked where it looked to be")
    finally:
        guest.close()


def kept(iso, work):
    """What is chosen is on the disk, and there after the next start."""
    disk = work / "disk.img"
    with disk.open("wb") as image:
        image.truncate(DISK_BYTES)
    volume = Volume(disk, work)
    volume.format()
    chosen = ("contrast on", "sticky on", "pointer 150", "magnify strip", "magnify 200", "reader on", "voice tr", "speed 150", "volume 60")
    lines = ("contrast=1", "sticky=1", "pointer=150", "magnifier=strip", "magnify=200", "reader=1", "voice=tr", "voicespeed=150", "voicevolume=060")
    shots, files = [], []
    for time_round in range(2):
        guest = Guest(iso, ["VGA,id=one,vgamem_mb=32", "piix3-ide,id=ide", "ide-hd,drive=disk0,bus=ide.0"], work,
                      ["-drive", f"if=none,id=disk0,file={disk},format=raw"])
        try:
            guest.wait(READY, seconds=180)
            guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
            time.sleep(1)
            if time_round == 0:
                run_line(guest, "layout us", "layout_us")
                for line in chosen:
                    start = run_line(guest, f"access {line}", "access")
                    guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
            run_line(guest, "clear", "clear")
            corner(guest)
            guest.press("x")
            width, height, data = guest.capture("one")
            # The caption with its letter, and the ground beside the windows.
            shots.append((crop((width, height, data), 0, height - BAR - CAPTION, width, CAPTION), data[3 * (width * (height - 200) + 8):][:3]))
        finally:
            guest.close()
        files.append(volume.get("settings.conf").decode())
    if shots[0] != shots[1] or shots[1][1] != bytes(3) or len(set(shots[1][0][2])) < 2:
        raise ValueError("the second start does not look as the first one was left")
    missing = [line for line in lines if any(line not in text.split() for text in files)]
    if missing:
        raise ValueError(f"settings.conf has no {missing}: {files[-1]!r}")
    print("PASS: what was chosen was on the disk and there after the next start: " + ", ".join(chosen))


def run(iso, work):
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=256"], work)
    try:
        guest.wait(READY, seconds=180)
        first = guest.wait(FIRST).groups()
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        run_line(guest, "layout us", "layout_us")
        if size_of(first[1]) != (1280, 800):
            raise ValueError(f"started on {first[1]}")
        applications(guest)
        row = magnifier(guest)
        reader(guest, row)
        programs(guest, row)
    finally:
        guest.close()
    screens(iso, work)
    kept(iso, work)


def main():
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_access_smoke.py ISO")
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-access-") as work:
            run(Path(sys.argv[1]), Path(work))
    except (RuntimeError, TimeoutError, OSError, ValueError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
