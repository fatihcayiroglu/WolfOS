#!/usr/bin/env python3
"""QEMU acceptance for the calculator's kinds (ADR-0527).

The model's tests compare its numbers with the host's; here `calc` runs as a
Ring 3 program on the desktop:

1. it prints the answers to a sum, a formula, whole numbers and units, and says
   when there is none;
2. in the scientific window, a formula and Enter leave what typing its answer
   and Enter leave, in degrees too, by the key for them;
3. in the programmer's window, a number stays the same in another number system
   and wraps around in a shorter word;
4. units change with the number, and a click on one makes it the one meant;
5. the graphs of x+x and 2x are the same picture and that of x is not; the
   wheel, a drag and the keys below change it, and `0` brings it back;
6. each kind is chosen by Ctrl with its number and by a click on the strip.
"""
import argparse
import tempfile
import time
from pathlib import Path

from qemu_desktop_access_smoke import CALC, click, corner, go, window_corner
from qemu_desktop_pictures_smoke import KEYS, WINDOW, command, crop, ended
from qemu_desktop_screens_smoke import Guest

TYPED = {**KEYS, "^": "shift 6", ";": "semicolon", "<": "shift comma", "!": "shift 1", "~": "shift grave_accent", "%": "shift 5"}
#: `user/apps/calc.rs`: the kinds' windows, the strip and the display's end.
SIZES = {"scientific": (300, 380), "programmer": (424, 380), "units": (330, 380), "graph": (420, 400)}
STRIP, TOP, GAP = 16, 92, 6
MODES = ("standard", *SIZES)


def require(what, why):
    if not what:
        raise ValueError(why)


class Calculator:
    def __init__(self, guest):
        self.guest = guest
        start = guest.mark()
        command(guest, "run calc &")
        guest.wait(WINDOW.format("Calculator"), start)
        corner(guest)
        self.x, self.y = window_corner(guest.capture("one"), 100)
        self.size = CALC

    def look(self, top=STRIP, bottom=None, size=None):
        width, height = size or self.size
        corner(self.guest)
        return crop(self.guest.capture("one"), self.x, self.y + top, width, (bottom or height) - top)

    def choose(self, mode):
        self.guest.press("ctrl", str(1 + MODES.index(mode)))
        self.size = SIZES.get(mode, CALC)
        time.sleep(0.5)

    def click(self, x, y):
        corner(self.guest)
        go(self.guest, self.x + x, self.y + y)
        click(self.guest)

    def key(self, n, columns, count, top, bottom=None):
        """Click key `n` of so many, below `top`."""
        width, height = self.size
        wide, high = (width - GAP) // columns, (height - top - GAP) // -(-count // columns)
        self.click(GAP + n % columns * wide + wide // 2 - 3, top + GAP + n // columns * high + high // 2 - 3)

    def type(self, text):
        for letter in text:
            self.guest.press(*TYPED.get(letter, letter).split())

    def line(self, text, enter=True):
        """What the window shows after a new line."""
        self.guest.press("esc")
        self.type(text)
        if enter:
            self.guest.press("ret")
        return self.look()


def printed(guest):
    for line, status in (("2*(3+4)", 0), ("sqrt 2", 0), ("0xff & 0x3c", 0), ("5 km in mi", 0), ("1/0", 1), ("2+", 1), ("5 km in kg", 1)):
        start = guest.mark()
        for letter in f"run calc {line}":
            guest.press(*{**TYPED, "&": "shift 7"}.get(letter, letter).split())
        guest.press("ret")
        ended(guest, "calc", status, start)
    print("PASS: calc printed sums, formulas, whole numbers and units, and refused what has no answer", flush=True)


def scientific(calc):
    calc.choose("scientific")
    empty = calc.line("", False)
    for formula, answer in (("2^10", "1024"), ("sqrt 144+1", "13"), ("5!", "120"), ("sin(pi/2)", "1"), ("0.1+0.2", "0.3")):
        shown, want = calc.line(formula), calc.line(answer)
        require(shown == want != empty, f"{formula} is not {answer}")
    require(calc.line("sin 30") != calc.line("0.5"), "angles are in degrees from the beginning")
    calc.key(0, 6, 42, TOP)
    require(calc.line("sin 30") == calc.line("0.5"), "sin 30 degrees is not a half")
    # By the keys: sin, 9, 0, =.
    calc.guest.press("esc")
    for n in (6, 10, 26, 29):
        calc.key(n, 6, 42, TOP)
    require(calc.look() == calc.line("1"), "the keys gave something else than typing")
    print("PASS: formulas gave their answers in the scientific window, typed and by its keys, in radians and degrees", flush=True)


def programmer(calc):
    calc.choose("programmer")
    typed = calc.line("0xff<<4")
    require(typed == calc.line("4080"), "0xff<<4 is not 4080")
    # HEX and back: the number stays the same.
    calc.click(14, TOP + 8)
    hexadecimal = calc.look()
    require(hexadecimal != typed, "hexadecimal looks like decimal")
    calc.click(14, TOP + 24)
    require(calc.look() == typed, "the number changed with the number system")
    # 64, 8, 16: 4080 is -16 in eight bits.
    calc.guest.press("esc")
    calc.key(35, 6, 36, TOP + 64)
    require(calc.line("127+1") == calc.line("-128"), "a word of 8 bits does not wrap around")
    print("PASS: whole numbers were shifted, shown in another number system and wrapped around", flush=True)


def units(calc):
    calc.choose("units")
    metres = calc.line("1000", False)
    rows = TOP + 42
    kilometres = lambda: calc.click(100, rows + 3 * 15 + 7)
    kilometres()
    # As many metres in a kilometre, but another line is the chosen one.
    require(calc.look(rows) != crop(metres, 0, rows - STRIP, *(calc.size[0], calc.size[1] - rows)), "the unit did not change")
    values = lambda: calc.look(rows, rows + 15)
    one = (calc.line("1", False), values())[1]
    calc.click(100, rows + 7)
    calc.line("1000", False)
    require(values() != one, "the chosen unit is not marked")
    kilometres()
    calc.line("1", False)
    require(values() == one, "one kilometre is not what it was")
    lengths = calc.look(rows)
    calc.click(2 + 54 + 20, TOP + 10)
    require(calc.look(rows) != lengths, "masses look like lengths")
    print("PASS: a number was shown in every unit of its kind, and a click chose another one", flush=True)


def graph(calc):
    calc.choose("graph")
    top = STRIP + 40
    picture = lambda: calc.look(top, calc.size[1] - 36)
    shown = lambda text: (calc.line(text, False), picture())[1]
    require(shown("x+x") == (home := shown("2x")) != shown("x"), "the graph of x+x is not that of 2x")
    require(shown("1/x") != shown("1/x;x"), "a second formula has no graph")
    require(shown("2x") == home, "the graph of 2x changed")
    low = calc.size[1] - 36
    button = lambda n: calc.key(n, 9, 9, low)
    button(0)
    near = picture()
    button(1)
    require(near != home and picture() == home, "larger and smaller again is not the same")
    # Dragged by the mouse, turned by its wheel, and put back.
    corner(calc.guest)
    go(calc.guest, calc.x + 200, calc.y + 200)
    event = lambda down: calc.guest.qmp.run("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
    event(True)
    time.sleep(0.2)
    go(calc.guest, 40, 30)
    event(False)
    time.sleep(0.2)
    moved = picture()
    require(moved != home, "the graph was not dragged")
    go(calc.guest, calc.x + 200, calc.y + 200)
    calc.guest.wheel(-2)
    require(picture() not in (moved, home), "the wheel did not make it larger")
    button(6)
    require(picture() == home, "0 does not bring the graph back")
    print("PASS: formulas had their graphs, which were made larger, dragged, turned by the wheel and put back", flush=True)


def strip(calc):
    seen = {}
    for mode in MODES:
        calc.choose(mode)
        calc.guest.press("esc")
        seen[mode] = calc.look(0)
    for n, mode in enumerate(MODES):
        width = calc.size[0] // len(MODES)
        calc.click(n * width + width // 2, STRIP // 2)
        calc.size = SIZES.get(mode, CALC)
        time.sleep(0.5)
        require(calc.look(0) == seen[mode], f"the strip does not lead to {mode}")
    print("PASS: Ctrl with a number and the strip led to each kind", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    iso = parser.parse_args().iso
    with tempfile.TemporaryDirectory(prefix="wolfos-calc-") as work:
        guest = Guest(iso, ["VGA,id=one"], Path(work))
        try:
            guest.wait("WOLFOS_DESKTOP_VIEWPORT ", seconds=180)
            start = guest.mark()
            command(guest, "layout us")
            guest.wait("WOLFOS_DESKTOP_LAYOUT name=us", start)
            printed(guest)
            calc = Calculator(guest)
            for part in (scientific, programmer, units, graph, strip):
                part(calc)
        finally:
            guest.close()


if __name__ == "__main__":
    main()
