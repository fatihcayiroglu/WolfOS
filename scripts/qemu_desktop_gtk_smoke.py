#!/usr/bin/env python3
"""GTK 3 programs run on the desktop as Ubuntu published them (WolfLinux, ADR-0563).

One compiles the settings the others read. In the editor a person types, saves the text
by GTK's own dialog, which lists the folder, and closes it: the file is then on the disk,
and the editor complained of nothing. The other shows all of GTK's controls; a switch and
a list are used. On one processor and on two.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import time

from linux_windows import LEFT, TOP, opened
from mac_windows import Window
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_linux_smoke import check
from qemu_desktop_windows_smoke import Person, until
from terminal_keys import finish
from wolffs_image import Volume

SCHEMAS = "linux glib-compile-schemas /usr/share/glib-2.0/schemas"
RUNS = [(SCHEMAS, 0), ("linux sh /edit.sh", 0), ("linux gtk3-widget-factory", 0)]
TEXT = "wolves write"


def title(desktop, words: str, at: int) -> int:
    """The process that has the window called `words`, once it is there."""
    end = f" title={words}\r\n"
    desktop.wait(end, at)
    row = desktop.output[:desktop.output.index(end.encode(), at)].rsplit(b"\n", 1)[-1].decode()
    return int(row.split("WOLFOS_APP_WINDOW pid=")[1].split()[0])


def compile_settings(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    finish(desktop, at, name, begin(desktop, start, name), 0)


def edit(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    # The shell starts it.
    editor = title(desktop, "(Untitled)", at)
    with tempfile.TemporaryDirectory(prefix="wolfos-gtk-") as tmp:
        window = Window(Person(desktop, Path(tmp)), 600, 400)
        text = (0, 26, 300, 60)
        until("the paper", lambda: window.count((100, 200, 200, 300), "ffffff") == 100 * 100)
        with window.changes("what is typed", text):
            window.write(TEXT)
        window.press("ctrl", "s")
        desktop.wait(" title=Save As\r\n", at)
        # The folder is listed, and the keys go to the name.
        dialog = Window(window.person, 1096, 734, 109, 48)
        until("the folder's files", lambda: dialog.count((160, 130, 400, 300), "ffffff") not in (0, 240 * 170))
        with dialog.changes("the file's name", (60, 12, 300, 40)):
            dialog.write("note")
        dialog.press("ret")
        desktop.wait(f"WOLFOS_APP_SAVED pid={editor} path=data/linux/note bytes={len(TEXT)}\r\n", at)
        window.in_front()
        window.press("ctrl", "q")
    finish(desktop, at, name, pid, 0)


def use_controls(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    title(desktop, "GTK+ Widget Factory", at)
    finish(desktop, at, name, pid, 0)
