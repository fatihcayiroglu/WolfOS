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

from linux_windows import LEFT, TOP, opened
from qemu_desktop_windows_smoke import Person, colour, count, until
from terminal_keys import finish

END = 52


class Window:
    """A person at the window that was just opened. Places are those inside it."""

    def __init__(self, person: Person, wide: int, high: int, left: int = LEFT, top: int = TOP):
        self.person, self.wide, self.high, self.left, self.top = person, wide, high, left, top
        self.press, self.write = person.press, person.write

    def look(self) -> list[bytes]:
        """Its lines."""
        screen, pixels = self.person.look()
        return [pixels[(y * screen + self.left) * 3:(y * screen + self.left + self.wide) * 3] for y in range(self.top, self.top + self.high)]

    def colour(self, x: int, y: int) -> str:
        return colour(self.person.look(), self.left + x, self.top + y)

    def count(self, place: tuple[int, int, int, int], wanted: str) -> int:
        left, top, right, bottom = place
        return count(self.person.look(), (self.left + left, self.top + top, self.left + right, self.top + bottom), wanted)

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
        left, top, right, bottom = place

        def part() -> list[bytes]:
            return [line[left * 3:right * 3] for line in self.look()[top:bottom]]

        before = part()
        yield
        until(what, lambda: part() != before)
        last = part()
        while (now := part()) != last:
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
    until("the drawing", lambda: window.colour(290, 112) == "cc2020" and window.count(drawing, "e0c020") > 1300)
    with window.changes("what is typed", (68, 40, 218, 64)):
        window.write("wolf")
    with window.changes("the name in capitals", (304, 42, 424, 62)):
        window.click(261, 52)
    window.click(24, 88)
    with window.changes("the bar", (250, 78, 424, 98)):
        window.drag(130, 88, 206, 88)
    # A list opens over the window.
    with window.changes("the list", (20, 134, 140, 180)):
        window.click(80, 121)
    window.press("down")
    window.press("down")
    with window.changes("the window without the list", (20, 134, 140, 180)):
        window.press("ret")
    with window.changes("the row chosen", (120, 190, 200, 204)):
        window.click(100, 197)
    window.click(354, 148)
    until("the triangle in blue", lambda: window.count(drawing, "2040cc") > 1300)
    window.write("ab")
    with window.changes("the question", (100, 40, 340, 110)):
        window.click(198, 121)
    with window.changes("the third wolf", (60, 206, 200, 222)):
        window.press("ret")
    window.press("ctrl", "m")
    with window.changes("the menu", (140, 28, 220, 60)):
        window.click(138, 12)
    window.click(160, 40)
    # The panel is a window of its own, a little to the right and below.
    panel = Window(window.person, 560, 400, LEFT + 40, TOP + 30)
    with panel.changes("the files", (16, 48, 400, 340)):
        window.press("ctrl", "o")
    with panel.changes("the file chosen", (300, 68, 500, 88)):
        panel.click(200, 78)
    with window.changes("the window without the files", (40, 120, 400, 300)):
        window.press("ret")
    with window.changes("the words marked", (224, 196, 300, 212)):
        window.drag(226, 204, 300, 204)
    window.press("ctrl", "c")
    window.click(380, 280)
    window.press("spc")
    with window.changes("the words again", (224, 212, 424, 240)):
        window.press("ctrl", "v")
    window.press("alt", "f4")
