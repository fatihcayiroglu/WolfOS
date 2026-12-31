#!/usr/bin/env python3
"""A GTK 4 program runs on the desktop as Ubuntu published it (WolfLinux, ADR-0579).

It shows all of GTK's controls. A person types in one, chooses from a list, ticks a box,
drags a slider and turns the page. On one processor and on two.
"""
from __future__ import annotations

from pathlib import Path
import tempfile

import desktop_look as look
from mac_windows import Window
from qemu_desktop_gtk_smoke import SCHEMAS, WIDE, across, compile_settings, main, still, title, work
from qemu_desktop_windows_smoke import Person, until
from terminal_keys import begin, finish

# What GTK says where there is no session bus, OpenGL or Vulkan.
SAID = ("Unable to acquire session bus", "Failed to realize renderer of type")


def use_controls(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    title(desktop, "GTK Widget Factory", at)
    with tempfile.TemporaryDirectory(prefix="wolfos-gtk4-") as tmp:
        person = Person(desktop, Path(tmp))
        # How wide it opens is up to how much of its text it has measured by then.
        person.press("meta_l", "up")
        still("the controls", lambda: across(person), lambda ends: ends[1] - ends[0] == WIDE)
        window = Window(person, WIDE, look.whole_window(800), 1, look.SCREEN_TOP)
        # Without the line that is chosen at first, where the caret blinks.
        still("all of them", lambda: window.part((412, 60, 540, 590)), lambda _: True)
        with window.changes("what is typed", (12, 236, 180, 262)):
            window.click(250, 250)
            window.press("ctrl", "a")
            window.write("wolf")
        # A list, which is a surface of its own, and what is chosen there.
        under, chosen = (412, 280, 536, 350), (418, 240, 500, 260)
        without, before = still("the controls below", lambda: window.part(under), lambda _: True, 0.5), window.part(chosen)
        with window.changes("the list", under):
            window.click(473, 250)
        window.press("down")
        window.press("ret")
        until("the window without the list", lambda: window.part(under) == without)
        until("what was chosen", lambda: window.part(chosen) != before)
        with window.changes("the tick", (12, 443, 32, 463)):
            window.click(70, 452)
        with window.changes("the slider", (560, 135, 830, 160)):
            window.drag(695, 147, 780, 170)
        with window.changes("the second page", (12, 60, 540, 590)):
            window.click(638, 23)
        window.press("alt", "f4")
    finish(desktop, at, name, pid, 0)


WORK = {SCHEMAS: compile_settings, "linux sh /start.sh gtk4-widget-factory": use_controls}


def run(iso: Path, files: Path, cpus: int) -> str:
    said, = work(iso, files, cpus, "gtk4", WORK, ("gtk4-widget-factory.said",), 128 << 20)
    *lines, end = said.splitlines()
    if end != "0" or [line for line in lines if line and not any(known in line for known in SAID)]:
        raise ValueError(f"{cpus} processors: the program said {said!r}")
    return f"PASS: {cpus} processors: a GTK 4 program as it was published: its controls used, all memory given back"


if __name__ == "__main__":
    raise SystemExit(main(run))
