#!/usr/bin/env python3
"""Qt 5 programs run on the desktop as Ubuntu published them (WolfLinux, ADR-0566).

In Qt's own example of an editor a person starts a new text, types, drags a word to
another place, saves the text by Qt's dialog, which lists the folder, and closes it: the
file is then on the disk. SpeedCrunch calculates, and what it found is in the history it
writes at its end. On one processor and on two.
"""
from __future__ import annotations

import json
from pathlib import Path
import tempfile

import desktop_look as look
from linux_windows import LEFT, TOP
from mac_windows import Window
from qemu_desktop_gtk_smoke import TEXT, TYPED, carry, main, still, title, work
from qemu_desktop_windows_smoke import Person
from terminal_keys import begin, finish

# The editor makes itself two thirds as high as a window can be.
HIGH = look.whole_window(800) * 2 // 3
SUM = "7.5+36"
HISTORY = "home/.local/share/SpeedCrunch/history.json"
# What Qt says where there is no OpenGL and every folder may be read.
SAID = ("QStandardPaths: wrong permissions on runtime directory", "qt.qpa.wayland: Failed to load client buffer integration",
        "qt.qpa.wayland: Available client buffer integrations: ")


def edit(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    editor = title(desktop, "example.html - Rich Text", at)
    with tempfile.TemporaryDirectory(prefix="wolfos-qt-") as tmp:
        window = Window(Person(desktop, Path(tmp)), 639, HIGH)
        # Below the first line, where the caret blinks. The mouse is over it.
        paper = (10, 130, 600, HIGH - 14)
        area = (paper[2] - paper[0]) * (paper[3] - paper[1])
        still("the example", lambda: window.count(paper, "ffffff"), lambda white: 0.3 < white / area < 0.95)
        window.press("ctrl", "n")
        still("the empty text", lambda: window.count(paper, "ffffff"), lambda white: white > area - 400, 0.5)
        with window.changes("what is typed", (0, 92, 300, 130)):
            window.write(TYPED)
        # Where it would come to there is a line, behind the text.
        carry(window, (70, 92, 100, 110), 100, 151)
        window.press("ctrl", "s")
        desktop.wait(" title=Save as...\r\n", at)
        dialog = Window(window.person, 624, 424, LEFT + 40, TOP + 30)
        files = (110, 60, 500, 340)
        area = (files[2] - files[0]) * (files[3] - files[1])
        still("the folder's files", lambda: dialog.count(files, "ffffff"), lambda white: 0.5 < white / area < 0.98)
        window.write("note.txt")
        # It says so in its last line once the dialog is over, whose shadow does not
        # reach where that line begins.
        with window.changes("that it is saved", (4, HIGH - 20, 40 - look.SHADOW, HIGH)):
            window.press("ret")
            desktop.wait(f"WOLFOS_APP_SAVED pid={editor} path=data/linux/note.txt bytes={len(TEXT)}\r\n", at)
        window.in_front()
        window.press("ctrl", "q")
    finish(desktop, at, name, pid, 0)


def calculate(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    title(desktop, "SpeedCrunch", at)
    with tempfile.TemporaryDirectory(prefix="wolfos-qt-") as tmp:
        window = Window(Person(desktop, Path(tmp)), 640, 480)
        # Above the line, where the caret blinks.
        results = (0, 24, 640, 430)
        still("the empty window", lambda: window.part(results), lambda _: True)
        # It draws much for its first letter. A slow machine takes longer for that than a
        # key is held before it repeats, and Qt then repeats it, though it is up again.
        with window.changes("the first letter", (0, 430, 640, 480)):
            window.press("1")
        still("the first letter at rest", lambda: window.part(results), lambda _: True)
        window.press("ctrl", "a")
        window.press("backspace")
        with window.changes("the result", results):
            for letter in SUM:
                window.press(*(["shift", "equal"] if letter == "+" else ["dot"] if letter == "." else [letter]))
            window.press("ret")
        still("the result at rest", lambda: window.part(results), lambda _: True)
        window.press("ctrl", "q")
    finish(desktop, at, name, pid, 0)


WORK = {"linux sh /start.sh textedit": edit, "linux sh /start.sh speedcrunch": calculate}


def run(iso: Path, files: Path, cpus: int) -> str:
    saved, history, *said = work(iso, files, cpus, "qt", WORK, ("note.txt", HISTORY, "textedit.said", "speedcrunch.said"), 192 << 20)
    if saved != TEXT:
        raise ValueError(f"{cpus} processors: the editor saved {saved!r}")
    if "43.5" not in json.dumps(json.loads(history)):
        raise ValueError(f"{cpus} processors: the calculator's history is {history!r}")
    for words in said:
        *lines, end = words.splitlines()
        if end != "0" or [line for line in lines if not line.startswith(SAID)]:
            raise ValueError(f"{cpus} processors: a program said {words!r}")
    return f"PASS: {cpus} processors: Qt 5 programs as they were published: a text typed, dragged and saved, a sum found and kept, all memory given back"


if __name__ == "__main__":
    raise SystemExit(main(run))
