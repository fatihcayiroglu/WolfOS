"""Use the windows of programs for macOS at WolfOS's desktop (ADR-0560).

`windows` is ours: it is typed in, clicked, scrolled, asked by a sheet and opens a
file, over keys, menus and buttons, and looks itself at what was done. Of the
programs libui published for macOS, each made with Apple's own tools and AppKit, some
are used as well.
"""
from __future__ import annotations

from contextlib import contextmanager
from pathlib import Path
import tempfile
import time

import desktop_look as look
from linux_windows import LEFT, TOP, opened
from qemu_desktop_windows_smoke import Person, colour, count, until
from terminal_keys import finish

END = 52
HUT_END = 55
PAPER_END = 56
# What the title of the window with the keys is painted with.
FRONT = bytes(look.ACTIVE).hex()


class Window:
    """A person at the window that was just opened. Places are those inside it."""

    def __init__(self, person: Person, wide: int, high: int, left: int = LEFT, top: int = TOP):
        self.person, self.wide, self.high, self.left, self.top = person, wide, high, left, top
        self.press, self.write = person.press, person.write

    def look(self) -> list[bytes]:
        """Its lines."""
        screen, pixels = self.person.look()
        return [pixels[(y * screen + self.left) * 3:(y * screen + self.left + self.wide) * 3] for y in range(self.top, self.top + self.high)]

    def part(self, place: tuple[int, int, int, int]) -> list[bytes]:
        left, top, right, bottom = place
        return [line[left * 3:right * 3] for line in self.look()[top:bottom]]

    def colour(self, x: int, y: int) -> str:
        return colour(self.person.look(), self.left + x, self.top + y)

    def count(self, place: tuple[int, int, int, int], wanted: str) -> int:
        left, top, right, bottom = place
        return count(self.person.look(), (self.left + left, self.top + top, self.left + right, self.top + bottom), wanted)

    def in_front(self) -> None:
        """The keys go to it: only then does its title have this colour."""
        until("the window in front", lambda: self.colour(self.wide * 3 // 4, -8) == FRONT)

    def click(self, x: int, y: int) -> None:
        self.person.click(self.left + x, self.top + y)

    def drag(self, x: int, y: int, to_x: int, to_y: int) -> None:
        self.person.move(self.left + x, self.top + y)
        self.person.send(("btn", {"button": "left", "down": True}))
        self.person.move(self.left + to_x, self.top + to_y)
        self.person.send(("btn", {"button": "left", "down": False}))

    @contextmanager
    def changes(self, what: str, place: tuple[int, int, int, int]):
        """What is done meanwhile is seen in `place`, where the pointer is not, and
        it comes to rest."""
        before = self.part(place)
        yield
        until(what, lambda: self.part(place) != before)
        last = self.part(place)
        while (now := self.part(place)) != last:
            last = now
            time.sleep(0.1)


def use(wide: int, high: int, title: str, end: int = 0):
    """What is done in the window `title` of a program that then ends with `end`."""
    def around(what):
        def whole(desktop, start: str, name: str) -> None:
            at, pid = opened(desktop, start, name, title)
            with tempfile.TemporaryDirectory(prefix="wolfos-mac-") as tmp:
                what(Window(Person(desktop, Path(tmp)), wide, high))
            finish(desktop, at, name, pid, end)
        return whole
    return around


@use(440, 324, "Mac window", END)
def use_window(window: Window) -> None:
    # The drawing: its paper, its triangle, and the disc between two colours.
    drawing = (284, 108, 424, 188)
    until("the drawing", lambda: window.colour(290, 112) == "cc2020" and window.count(drawing, "dfbf20") > 1300)
    with window.changes("what is typed", (68, 40, 218, 64)):
        window.write("wolf")
    with window.changes("the name in capitals", (304, 42, 424, 62)):
        window.click(261, 52)
    window.click(24, 88)
    with window.changes("the bar", (250, 78, 424, 98)):
        window.drag(130, 88, 206, 88)
    # A list opens over the window.
    under = (96, 134, 140, 180)
    without = window.part(under)
    with window.changes("the list", under):
        window.click(80, 121)
    window.press("down")
    window.press("down")
    window.press("ret")
    until("the window without the list", lambda: window.part(under) == without)
    with window.changes("the row chosen", (120, 190, 200, 204)):
        window.click(100, 197)
    window.click(354, 148)
    until("the triangle in blue", lambda: window.count(drawing, "2040cc") > 1300)
    window.write("ab")
    window.click(198, 121)
    # The question is a window too.
    Window(window.person, 420, 140, LEFT + 40, TOP + 30).in_front()
    with window.changes("the third wolf", (60, 206, 200, 222)):
        window.press("ret")
    window.in_front()
    window.press("ctrl", "m")
    with window.changes("the menu", (140, 28, 220, 60)):
        window.click(138, 12)
    # The mouse and the keys are two devices: each waits until the other was heard.
    with window.changes("the window without the menu", (190, 28, 220, 60)):
        window.click(160, 40)
    # The panel is a window of its own, a little to the right and below.
    panel = Window(window.person, 560, 400, LEFT + 40, TOP + 30)
    window.press("ctrl", "o")
    panel.in_front()
    # Every other row is a little darker.
    until("the files", lambda: panel.colour(300, 58) == "ffffff" and panel.colour(300, 78) == "f3f5f8")
    with panel.changes("the file chosen", (300, 68, 500, 88)):
        panel.click(200, 78)
    window.press("ret")
    window.in_front()
    with window.changes("the words marked", (224, 196, 300, 212)):
        window.drag(226, 204, 300, 204)
    window.press("ctrl", "c")
    time.sleep(0.5)
    with window.changes("the words not marked", (224, 196, 300, 212)):
        window.click(380, 280)
    window.press("spc")
    with window.changes("the words again", (224, 212, 424, 240)):
        window.press("ctrl", "v")
    window.press("alt", "f4")


@use(452, 320, "Hut", HUT_END)
def use_hut(window: Window) -> None:
    """All of it is as its nib files say; it ends when it was told twice more."""
    fire = (244, 194, 326, 296)
    until("the fire", lambda: window.count(fire, "ff8000") > 7000)
    with window.changes("the time", (18, 172, 188, 196)):
        window.click(160, 184)
    window.press("ret")


@use(380, 220, "Untitled 2", PAPER_END)
def use_paper(window: Window) -> None:
    """What a person writes is saved in a file, and nothing of it is lost at the end."""
    all_ = (0, 0, 380, 60)
    until("the paper", lambda: window.colour(200, 100) == "ffffff")
    with window.changes("what is written", all_):
        window.write("wolf")
    window.press("ctrl", "s")
    time.sleep(1)
    # The name that is there is chosen, so that another takes its place.
    window.write("woods")
    window.press("ret")
    time.sleep(1)
    with window.changes("more", all_):
        window.write(" den")
    # It asks at its end, and there is a way back.
    window.press("alt", "f4")
    time.sleep(1)
    window.press("esc")
    time.sleep(1)
    window.press("alt", "f4")
    time.sleep(1)
    window.press("ret")


@use(640, 504, "libui Control Gallery")
def use_gallery(window: Window) -> None:
    until("the gallery", lambda: window.colour(400, 220) == "ffffff")
    with window.changes("the tick", (122, 98, 140, 104)):
        window.click(131, 107)
    with window.changes("what is typed", (232, 210, 560, 230)):
        window.write("wolf")
    with window.changes("numbers and lists", (30, 90, 600, 480)):
        window.click(318, 55)
    # The number, the slider and the bar say the same.
    with window.changes("the number", (75, 142, 260, 162)):
        window.drag(79, 181, 150, 181)
    with window.changes("the list", (360, 165, 560, 230)):
        window.click(450, 150)
    window.press("down")
    with window.changes("what is chosen", (355, 145, 520, 160)):
        window.press("ret")
    with window.changes("dates, files and colours", (30, 90, 600, 480)):
        window.click(445, 55)
    # What it says stands in a window of its own, and nothing else goes on until it is read.
    box = Window(window.person, 420, 140, LEFT + 40, TOP + 30)
    with box.changes("the message", (0, 0, 420, 100)):
        window.click(389, 170)
    box.in_front()
    box.press("ret")
    window.in_front()
    window.press("alt", "f4")


@use(640, 504, "libui Histogram Example")
def use_histogram(window: Window) -> None:
    graph = (150, 24, 620, 460)
    until("the graph", lambda: window.count(graph, "1e90ff") > 500)
    with window.changes("another value", graph):
        window.click(128, 52)
    window.press("alt", "f4")
