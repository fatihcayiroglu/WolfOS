#!/usr/bin/env python3
"""QEMU acceptance for the desktop's own comforts (ADR-0497 to ADR-0505), on
the normal ISO with a WolfFS disk.

- The button under the pointer lights up in a title bar and goes out again.
- The panel of notices opens from the keyboard and leaves nothing behind.
- The launcher finds a program by a part of its name and starts it.
- WolfTerminal's older lines come back by Shift+Home and the wheel, a letter
  typed leads back to the newest, and `clear` leaves none (ADR-0550).
- `calc -` answers the lines typed for it, until Ctrl-D (ADR-0551).
- With the filter for greys nothing on the screen has a colour, and without it
  the picture is the one before.
- Letters smoothed by stripes have coloured edges, others none.
- The pointer has the colour chosen.
- Programs have the desktop's colours and can tell the person something
  (ADR-0505).
- In Turkish the settings and the calculator say something else, the
  calculator's window has its Turkish name, and in English all is as before
  (ADR-0533).
- With slow keys a short press writes nothing and a long one does; with bounce
  keys the second of two quick presses is left out.
- A desktop is added and named, and it, its name, the windows' places and all
  settings are there after the machine is started again.

Port I/O only; emulator evidence, no physical screen or keyboard."""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import time

import desktop_look as look
from qemu_desktop_access_smoke import BAR, MONITOR, SETTINGS, corner, go, run_line
from qemu_desktop_pictures_smoke import EXIT, STATUS, WINDOW, command, crop, ended
from qemu_desktop_screens_smoke import READY, Guest
from qemu_desktop_viewport_smoke import SCALE
from wolffs_image import Volume

DISK_BYTES = 16 * 1024 * 1024
#: The lit close button.
CLOSE = bytes(look.DANGER)
#: `model/src/comfort.rs`: the yellow pointer.
YELLOW = bytes((0xff, 0xe6, 0x00))
#: WolfTerminal's text on a screen of 1280x800.
TERMINAL_WIDTH = look.terminal_grid(1280, 800)[0] * look.EVEN[0]
#: `user/sdk/rust/look.rs`: the light theme's keys and written ground.
LIGHT_KEYS = bytes((0xd3, 0xda, 0xe4))
LIGHT_GROUND = bytes((0xff, 0xff, 0xff))
START = "layout=us\nwindows=kept\n"
#: What is chosen before the machine is started again.
KEPT = ("motion=0", "slowkeys=300", "bouncekeys=600", "pointercolour=yellow", "colourfilter=red", "letteredges=bgr", "alerts=both", "voice=tr")


def below(shot):
    """The screen below the status bar, whose clock goes on."""
    return crop(shot, 0, STATUS, shot[0], shot[1] - STATUS)


def coloured(picture):
    """Pixels that are no grey."""
    data = picture[2]
    return sum(r != g or g != b for r, g, b in zip(data[::3], data[1::3], data[2::3]))


def require(what, why):
    if not what:
        raise ValueError(why)


def pixels(picture, colour):
    data = picture[2]
    return sum(data[i:i + 3] == colour for i in range(0, len(data), 3))


def hold(guest, key, milliseconds):
    """One press as long as that."""
    guest.qmp.run("send-key", keys=[{"type": "qcode", "data": key}], **{"hold-time": milliseconds})
    time.sleep(milliseconds / 1000 + 0.3)


def start(iso, work, disk):
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=32", "piix3-ide,id=ide", "ide-hd,drive=disk0,bus=ide.0"], work,
                  ["-drive", f"if=none,id=disk0,file={disk},format=raw"])
    try:
        guest.wait(READY, seconds=180)
        guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
        time.sleep(1)
    except BaseException:
        guest.close()
        raise
    return guest


def apart(one, other):
    """The columns and rows in which two pictures of a size differ."""
    width, height = one[:2]
    rows = [y for y in range(height) if one[2][y * width * 3:(y + 1) * width * 3] != other[2][y * width * 3:(y + 1) * width * 3]]
    columns = [x for x in range(width) if any(one[2][(y * width + x) * 3:][:3] != other[2][(y * width + x) * 3:][:3] for y in rows)]
    return (columns[0], rows[0], columns[-1] + 1, rows[-1] + 1) if rows else None


def same(guest, before, what):
    now = below(guest.capture("one"))
    if now != before:
        raise ValueError(f"the screen is not as it was {what}: {apart(now, before)} of {before[:2]} differs")


def buttons(guest):
    """The close button of WolfTerminal, wherever that is."""
    x, y = SCALE.findall(guest.text.encode())[-1][4:6]
    corner(guest)
    before = below(guest.capture("one"))
    go(guest, int(x) + TERMINAL_WIDTH + look.BORDER - look.CLOSE_FROM_RIGHT, int(y) - look.TITLE_H + look.BUTTON_MIDDLE)
    lit = pixels(below(guest.capture("one")), CLOSE)
    if not look.BUTTON ** 2 // 2 <= lit <= look.BUTTON ** 2:
        raise ValueError(f"{lit} pixels of the close button are lit")
    corner(guest)
    same(guest, before, "once the pointer left the button")
    print("PASS: the close button lit up under the pointer and went out")
    return before


def panel(guest, before):
    guest.press("meta_l", "n")
    if below(guest.capture("one")) == before:
        raise ValueError("Left GUI+N shows no panel")
    guest.press("down")
    guest.press("esc")
    same(guest, before, "once the panel was closed")
    print("PASS: the panel of notices opened and closed with nothing left of it")


def launcher(guest):
    begun = guest.mark()
    guest.press("meta_l")
    guest.wait("WOLFOS_DESKTOP_LAUNCHER state=open", begun)
    for letter in "hell":
        guest.press(letter)
    guest.press("ret")
    ended(guest, "hello", 0, begun)
    print("PASS: the launcher found hello by four letters and started it")


def older(guest):
    x, y = (int(n) for n in SCALE.findall(guest.text.encode())[-1][4:6])
    run_line(guest, "clear", "clear")
    run_line(guest, "font", "font")
    # The command and what it wrote, without the mark at the right edge.
    first = lambda picture: crop(picture, x, y, TERMINAL_WIDTH - 10, 11 * look.EVEN[1])
    corner(guest)
    wanted = first(guest.capture("one"))
    for _ in range(4):
        run_line(guest, "help", "help")
    newest = below(guest.capture("one"))
    require(first(guest.capture("one")) != wanted, "font is still on the screen after four times help")
    guest.press("shift", "home")
    require(first(guest.capture("one")) == wanted, "Shift+Home does not show the first line")
    guest.press("shift", "end")
    same(guest, newest, "after Shift+End")
    guest.press("shift", "pgup")
    page = below(guest.capture("one"))
    require(page != newest, "Shift+Page Up shows nothing older")
    guest.press("x")
    guest.press("backspace")
    same(guest, newest, "after a letter was typed and taken back")
    go(guest, x + 200, y + 100)
    still = below(guest.capture("one"))
    guest.wheel(-3)
    require(below(guest.capture("one")) != still, "the wheel shows nothing older")
    guest.wheel(3)
    require(below(guest.capture("one")) == still, "the wheel does not lead back")
    run_line(guest, "clear", "clear")
    corner(guest)
    empty = below(guest.capture("one"))
    guest.press("shift", "home")
    same(guest, empty, "after clear: there are older lines")
    print("PASS: older lines came back by the keys and the wheel, and clear left none")


def typed(guest):
    """The end tells what the last line was answered."""
    for lines, code in ((("7/0", "6-2"), 0), (("6-2", "7/0"), 1)):
        begun = guest.mark()
        command(guest, "run calc -")
        guest.wait("WOLFOS_APP_SPAWN name=calc ", begun)
        for line in lines:
            command(guest, line)
        guest.press("ctrl", "d")
        ended(guest, "calc", code, begun)
    run_line(guest, "clear", "clear")
    print("PASS: a program answered the lines typed for it until Ctrl-D")


def looks(guest):
    run_line(guest, "clear", "clear")
    corner(guest)
    run_line(guest, "access filter grey", "access")
    grey = guest.capture("one")
    if coloured(grey) or len(set(grey[2])) < 5:
        raise ValueError(f"{coloured(grey)} pixels have a colour with the filter for greys")
    run_line(guest, "access filter off", "access")
    if not coloured(guest.capture("one")):
        raise ValueError("the filter for greys stayed")
    run_line(guest, "scale 150", "scale")
    # A canvas in greys: what has a colour is a letter's edge.
    run_line(guest, "access contrast on", "access")
    edges = {}
    for kind in ("grey", "rgb", "bgr"):
        run_line(guest, f"access edges {kind}", "access")
        run_line(guest, "clear", "clear")
        for letter in "wolf":
            guest.press(letter)
        corner(guest)
        shot = guest.capture("one")
        edges[kind] = coloured(crop(shot, 0, STATUS, shot[0], shot[1] - STATUS - 2 * BAR))
        for _ in "wolf":
            guest.press("backspace")
    if min(edges["rgb"], edges["bgr"]) < edges["grey"] + 20:
        raise ValueError(f"letters have no coloured edges: {edges}")
    run_line(guest, "access edges grey", "access")
    run_line(guest, "access contrast off", "access")
    run_line(guest, "scale 100", "scale")
    run_line(guest, "access pointer yellow", "access")
    corner(guest)
    go(guest, 40, 300)
    if pixels(guest.capture("one"), YELLOW) < 20:
        raise ValueError("the pointer is not yellow")
    print(f"PASS: greys only and back; {edges['rgb']} and {edges['bgr']} pixels of letters' edges in colour, "
          f"{edges['grey']} without; a yellow pointer")


def programs(guest):
    """The calculator and plot, open while the theme changes."""
    run_line(guest, "access theme light", "access")
    for name, light in (("calc", LIGHT_KEYS), ("apps/plot.elf", LIGHT_GROUND)):
        title = "Calculator" if name == "calc" else "Plot"
        begun = guest.mark()
        command(guest, f"run {name} &")
        guest.wait(WINDOW.format(f'"?{title}"?'), begun)
        time.sleep(0.5)
        if pixels(guest.capture("one"), light) < 2000:
            raise ValueError(f"{title} is not as light as the desktop")
        if name != "calc":
            before = crop(guest.capture("one"), 0, 0, 1000, 30)
            guest.press("n")
            if crop(guest.capture("one"), 0, 0, 1000, 30) == before:
                raise ValueError("the status bar has no notice of plot's")
        guest.press("alt", "f4")
        guest.wait(EXIT.format(title.lower() if name != "calc" else "calc"), begun)
        guest.press("meta_l", "1")
        time.sleep(0.3)
    run_line(guest, "access theme dark", "access")
    print("PASS: a Rust and a C program have the desktop's light colours, and the C one told the person something")


def language(guest):
    """WolfSettings and the calculator, while the language changes."""
    begun = guest.mark()
    command(guest, "run calc &")
    guest.wait(WINDOW.format('"?Calculator"?'), begun)

    def shown(name):
        """The screen in that language, WolfSettings above WolfTerminal."""
        guest.press("meta_l", "1")
        run_line(guest, f"language {name}", "language")
        run_line(guest, "clear", "clear")
        guest.press("meta_l", "3")
        corner(guest)
        time.sleep(1.5)
        return below(guest.capture("one"))

    # Opened before the first picture, so that WolfSettings says the same of
    # where it is written in all of them.
    guest.press("meta_l", "3")
    guest.wait(f"WOLFOS_DESKTOP_WINDOW app={SETTINGS} state=open\r?\n", begun)
    shown("tr")
    english = shown("en")
    turkish = shown("tr")
    bar = lambda shot: crop(shot, 0, shot[1] - BAR, shot[0], BAR)
    if bar(turkish) == bar(english):
        raise ValueError("the calculator's window has its English name still")
    changed = sum(turkish[2][i:i + 3] != english[2][i:i + 3] for i in range(0, len(english[2]), 3))
    # A few hundred letters in WolfSettings alone.
    if changed < 3000:
        raise ValueError(f"only {changed} pixels are not as in English")
    begun = guest.mark()
    if again := apart(shown("en"), english):
        raise ValueError(f"the screen is not as it was in English: {again} differs")
    guest.press("alt", "f4")
    guest.wait(f"WOLFOS_DESKTOP_WINDOW app={SETTINGS} state=closed\r?\n", begun)
    # Only WolfTerminal and the calculator are open now.
    guest.press("meta_l", "1")
    guest.press("alt", "tab")
    guest.press("alt", "f4")
    guest.wait(EXIT.format("calc"), begun)
    guest.press("meta_l", "1")
    print(f"PASS: {changed} pixels said it in Turkish, in WolfSettings and in the calculator, and all was English again after it")


def keys(guest):
    """What two presses write: a picture of the line tells."""
    corner(guest)
    run_line(guest, "clear", "clear")
    empty = below(guest.capture("one"))
    guest.press("x")
    one = below(guest.capture("one"))
    guest.press("backspace")
    same(guest, empty, "after one letter was taken back")
    run_line(guest, "access bounce 600", "access")
    # From here on each line is typed slowly enough by itself: no letter
    # comes twice in a row but in "access" and "off".
    run_line(guest, "clear", "clear")
    guest.press("x")
    guest.press("x")
    same(guest, one, "with one x: the second quick press counted")
    time.sleep(0.7)
    hold(guest, "backspace", 60)
    same(guest, empty, "before the x")
    settle(guest, "access bounce off")
    run_line(guest, "access slow 300", "access")
    time.sleep(0.5)
    before = below(guest.capture("one"))
    guest.press("x")
    same(guest, before, "before a short press")
    hold(guest, "x", 700)
    if below(guest.capture("one")) == before:
        raise ValueError("a long press wrote nothing with slow keys")
    hold(guest, "backspace", 420)
    same(guest, before, "before the long press")
    settle(guest, "access slow off", 420)
    print("PASS: a short press wrote nothing with slow keys, a long one did; of two quick ones one counted")


def settle(guest, line, milliseconds=60):
    """A command typed so that both kinds of patience let it through."""
    names = {" ": "spc"}
    begun = guest.mark()
    last = None
    for letter in line:
        if letter == last:
            time.sleep(0.7)
        hold(guest, names.get(letter, letter), milliseconds)
        last = letter
    hold(guest, "ret", milliseconds)
    guest.wait("WOLFOS_DESKTOP_COMMAND name=access\r?\n", begun)


def desktops(guest):
    """A window in half of the screen, and a desktop more."""
    begun = run_line(guest, "settings", "open")
    guest.wait(f"WOLFOS_DESKTOP_WINDOW app={SETTINGS} state=open\r?\n", begun)
    guest.press("meta_l", "1")
    time.sleep(0.3)
    guest.press("meta_l", "right")
    guest.press("meta_l", "tab")
    time.sleep(0.5)
    guest.press("insert")
    guest.press("f2")
    for letter in "work":
        guest.press(letter)
    guest.press("ret")
    guest.press("esc")
    guest.press("meta_l", "ctrl", "1")
    time.sleep(0.5)


def run(iso, work):
    disk = work / "disk.img"
    with disk.open("wb") as image:
        image.truncate(DISK_BYTES)
    volume = Volume(disk, work)
    volume.format()
    volume.put("settings.conf", START.encode())
    guest = start(iso, work, disk)
    try:
        # Its numbers change by themselves.
        begun = guest.mark()
        guest.press("meta_l", "2")
        time.sleep(0.3)
        guest.press("alt", "f4")
        guest.wait(f"WOLFOS_DESKTOP_WINDOW app={MONITOR} state=closed\r?\n", begun)
        guest.press("meta_l", "1")
        run_line(guest, "clear", "clear")
        panel(guest, buttons(guest))
        launcher(guest)
        older(guest)
        typed(guest)
        looks(guest)
        run_line(guest, "install plot", "install")
        programs(guest)
        language(guest)
        keys(guest)
        desktops(guest)
        # What follows is to end above the part that is compared.
        run_line(guest, "clear", "clear")
        for line in ("motion off", "alerts both", "edges bgr", "filter red", "bounce 600"):
            run_line(guest, f"access {line}", "access")
        run_line(guest, "language tr", "language")
        run_line(guest, "clear", "clear")
        settle(guest, "access slow 300")
        # The windows' places are written once they stood still.
        time.sleep(5)
        corner(guest)
        left = below(guest.capture("one"))
    finally:
        guest.close()
    settings, spaces = (volume.get(name).decode() for name in ("settings.conf", "desktops.conf"))
    missing = [line for line in KEPT if line not in settings.split()]
    if missing or "work" not in spaces:
        raise ValueError(f"not on the disk: {missing}; {settings!r} {spaces!r}")
    guest = start(iso, work, disk)
    try:
        corner(guest)
        again = below(guest.capture("one"))
        # What the windows say differs: the terminal starts empty. Their
        # edges, the desktop beside them and the taskbar don't.
        width, height = left[:2]
        for name, area in (("WolfSettings' left edge", (0, 0, 562, height)), ("WolfTerminal's lower end", (width // 2 + 8, height * 3 // 4, width // 2 - 8, height - height * 3 // 4)),
                           ("the taskbar", (0, height - BAR, width, BAR))):
            if differ := apart(crop(again, *area), crop(left, *area)):
                raise ValueError(f"{name} is not as it was left: {differ} of {area}")
    finally:
        guest.close()
    print("PASS: a fifth desktop named work, the windows' places and every setting were there after the next start")


def main():
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_comfort_smoke.py ISO")
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-comfort-") as work:
            run(Path(sys.argv[1]), Path(work))
    except (RuntimeError, TimeoutError, OSError, ValueError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
