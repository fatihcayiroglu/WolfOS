"""Use the windows of programs for macOS at WolfOS's desktop (ADR-0560).

`windows` looks at most of what it does itself; here it is looked at, typed in, clicked,
asked by a key of its menu and closed. The others are the examples that libui's project
published for macOS: `timer` writes a line each second, and `test` has a table with pictures
and asks for the name of a file.
"""
from __future__ import annotations

from pathlib import Path
import tempfile

from linux_windows import LEFT, TOP, opened
from qemu_desktop_windows_smoke import Person, colour, count, until
from terminal_keys import finish

END = 52
# The program's menus are above what it has in the window.
MENUS = 26
RED, BLUE, YELLOW = "cc2020", "2040cc", "e0c020"
ACCENT, CHOSEN, PAPER, RED_ROW = "1f6fd0", "b9d6f8", "ffffff", "ff0000"


def used(desktop, start: str, name: str, title: str, end: int, use) -> None:
    at, pid = opened(desktop, start, name, title)
    with tempfile.TemporaryDirectory(prefix="wolfos-mac-") as tmp:
        person = Person(desktop, Path(tmp))
        use(person, desktop, pid, at)
        person.press("alt", "f4")
    finish(desktop, at, name, pid, end)


def inside(across: int, down: int) -> tuple[int, int]:
    return LEFT + across, TOP + MENUS + down


def is_dark(pixel: str) -> bool:
    return max(bytes.fromhex(pixel)) < 0x90


def written(person: Person, left: int, top: int, right: int, bottom: int) -> int:
    """How many pixels of a part of the window look like letters."""
    screen = person.look()
    (left, top), (right, bottom) = inside(left, top), inside(right, bottom)
    return sum(is_dark(colour(screen, x, y)) for y in range(top, bottom) for x in range(left, right))


def use_windows(desktop, start: str, name: str) -> None:
    def use(person: Person, *_) -> None:
        def shows() -> list[str]:
            # Rows of a view count from below, those of the screen from above.
            screen = person.look()
            return [colour(screen, *inside(20 + x, 300 + y)) for x, y in ((20, 20), (60, 20), (20, 60), (60, 60))]

        until("its colours", lambda: (seen := shows())[0] == YELLOW and seen[1] == BLUE and seen[2] == RED)
        person.write("wolf")
        until("what was typed", lambda: written(person, 24, 78, 100, 98) > 40)
        person.press("ret")
        person.press("ctrl", "k")
        for x, y in ((20, 20), (60, 20), (20, 60), (60, 60)):
            person.click(*inside(20 + x, 300 + y))

    used(desktop, start, name, "Mac window", END, use)


def use_timer(desktop, start: str, name: str) -> None:
    def use(person: Person, *_) -> None:
        # Each second there is one more line, 17 high, in what lies below the button.
        def lines() -> int:
            return sum(written(person, 24, n * 17 + 57, 180, n * 17 + 71) > 40 for n in range(8))

        until("a line", lambda: lines() >= 1)
        until("three lines", lambda: lines() >= 3)

    used(desktop, start, name, "Hello", 0, use)


def use_table(desktop, start: str, name: str) -> None:
    def use(person: Person, desktop, *_) -> None:
        def at(x: int, y: int) -> str:
            return colour(person.look(), *inside(x, y))

        # The last group of pages has a table, whose fourth row is red.
        person.click(*inside(315, 13))
        row = [100 + 19 * n for n in range(12)]
        until("the table", lambda: at(191, row[3]) == RED_ROW and at(191, row[4]) == PAPER)
        pictures = {colour(person.look(), *inside(x, row[0] + y)) for x in range(124, 139) for y in range(-7, 7)}
        if len(pictures) < 4:
            raise ValueError(f"the picture in the first row has only {pictures}")
        person.click(*inside(31, row[5]))
        until("the row that was clicked", lambda: at(191, row[5]) == CHOSEN)
        person.press("down")
        until("the row below it", lambda: at(191, row[6]) == CHOSEN and at(191, row[5]) != CHOSEN)
        box = (*inside(365, row[1] - 8), *inside(381, row[1] + 8))
        person.click(*inside(373, row[1]))
        person.move(*inside(191, row[0]))
        until("the box that was checked", lambda: count(person.look(), box, ACCENT) > 100)
        # A name that is asked for in a window of its own.
        person.click(*inside(49, 13))
        person.click(*inside(393, 48))
        said = len(desktop.output)
        person.click(*inside(58, 105))
        desktop.wait(" title=Save\r\n", said)
        person.write("notes")
        person.press("ret")
        until("the name", lambda: written(person, 100, 98, 200, 112) > 100)

    used(desktop, start, name, "Main Window", 0, use)


# In C++, with a thread that writes the lines.
use_threads = use_timer
