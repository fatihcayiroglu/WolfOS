"""Use the windows of Linux programs at WolfOS's desktop (ADR-0558).

`window` speaks Wayland itself. It is looked at, typed in, clicked in each of its three
surfaces, copies and pastes over WolfOS's clipboard, and is closed. `simple-shm` is
Weston's, as Ubuntu publishes it, over the published Wayland library: it draws a new
picture each time it is told that the last one was shown.
"""
from __future__ import annotations

from pathlib import Path
import tempfile
import time

import desktop_look as look
from qemu_desktop_windows_smoke import Person, colour, count, until
from terminal_keys import begin, finish

END = 45
# Where the first window's inside is.
LEFT, TOP = look.PROGRAM
RED, BLUE, YELLOW = "cc2020", "2040cc", "e0c020"


def opened(desktop, start: str, name: str, title: str) -> tuple[int, int]:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    mark = f"WOLFOS_APP_WINDOW pid={pid} "
    desktop.wait(mark, at)
    desktop.wait(f" title={title}\r\n", desktop.output.index(mark.encode(), at))
    return at, pid


def use_window(desktop, start: str, name: str) -> None:
    at, pid = opened(desktop, start, name, "Linux window")
    with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
        person = Person(desktop, Path(tmp))

        def shows(across: int, down: int, wanted: str) -> bool:
            return colour(person.look(), LEFT + across, TOP + down) == wanted

        until("the window", lambda: shows(299, 199, RED) and shows(19, 30, RED) and shows(70, 69, RED))
        inside = (LEFT, TOP, LEFT + 300, TOP + 200)
        if (blue := count(person.look(), inside, BLUE)) != 50 * 40:
            raise ValueError(f"the part of its own has {blue} pixels")
        person.write("wolf")
        # What it copies it gets back from WolfOS.
        person.press("ctrl", "c")
        person.press("ctrl", "v")
        person.click(LEFT + 230, TOP + 60)
        person.click(LEFT + 40, TOP + 50)
        person.click(LEFT + 100, TOP + 100, "right")
        # The pointer may hide some of it.
        until("the menu", lambda: count(person.look(), inside, YELLOW) > 100 * 60 - 400)
        person.click(LEFT + 150, TOP + 130)
        until("the window without its menu", lambda: count(person.look(), inside, YELLOW) == 0)
        person.press("alt", "f4")
    finish(desktop, at, name, pid, END)


def use_published(desktop, start: str, name: str) -> None:
    at, pid = opened(desktop, start, name, "simple-shm")
    with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
        person = Person(desktop, Path(tmp))

        def picture() -> list[str]:
            screen = person.look()
            return [colour(screen, LEFT + x, TOP + y) for y in range(5, 245, 8) for x in range(5, 245, 8)]

        until("a picture of many colours", lambda: len(set(picture())) > 50)
        for _ in range(3):
            before = picture()
            until("the next picture", lambda: picture() != before)
            time.sleep(0.2)
        person.press("alt", "f4")
    finish(desktop, at, name, pid, 0)
