#!/usr/bin/env python3
"""Qt 6 programs run on the desktop as Ubuntu published them (WolfLinux, ADR-0579).

In Qt's own example of an editor a person types, writes the text as a PDF file, and prints
it to another by Qt's printing dialog. qpdfview, which reads PDF by Poppler, then shows
each with the text on its page. On one processor and on two.
"""
from __future__ import annotations

from pathlib import Path
import re
import tempfile

import desktop_look as look
from linux_windows import LEFT, TOP
from mac_windows import Window
from qemu_desktop_gtk_smoke import main, still, title, work
from qemu_desktop_qt_smoke import HIGH, SAID
from qemu_desktop_windows_smoke import Person
from terminal_keys import begin, finish

TEXT = "wolves print"


def write(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    editor = title(desktop, "example.html - Rich Text", at)
    with tempfile.TemporaryDirectory(prefix="wolfos-qt6-") as tmp:
        window = Window(Person(desktop, Path(tmp)), 639, HIGH)
        # Below the first line, where the caret blinks.
        paper = (10, 130, 600, HIGH - 24)
        area = (paper[2] - paper[0]) * (paper[3] - paper[1])
        still("the example", lambda: window.count(paper, "ffffff"), lambda white: 0.3 < white / area < 0.98)
        window.press("ctrl", "n")
        still("the empty text", lambda: window.count(paper, "ffffff"), lambda white: white > area - 400, 0.5)
        with window.changes("what is typed", (0, 90, 300, 130)):
            window.write(TEXT)
        window.click(160, 38)
        desktop.wait(" title=Export PDF\r\n", at)
        dialog = Window(window.person, 624, 412, LEFT + 40, TOP + 30)
        files = (130, 60, 600, 320)
        still("the folder's files", lambda: dialog.count(files, "ffffff"), lambda white: white > 470 * 260 // 2)
        dialog.write("out.pdf")
        # It says so in its last line once the dialog is over.
        with window.changes("that it is written", (4, HIGH - 20, 40 - look.SHADOW, HIGH)):
            dialog.press("ret")
            desktop.wait(f"WOLFOS_APP_SAVED pid={editor} path=data/linux/out.pdf bytes=", at)
        window.in_front()
        window.press("ctrl", "p")
        desktop.wait(" title=Print Document\r\n", at)
        dialog = Window(window.person, 339, 183, LEFT + 40, TOP + 30)
        dialog.in_front()
        still("how to print", lambda: dialog.part((0, 0, 339, 100)), lambda _: True)
        dialog.click(150, 119)
        # In the folder that is named there already.
        dialog.press("end")
        dialog.write("print.pdf")
        dialog.press("ret")
        desktop.wait(f"WOLFOS_APP_SAVED pid={editor} path=data/linux/home/print.pdf bytes=", at)
        window.in_front()
        window.press("ctrl", "q")
        # The text itself is not kept.
        desktop.wait(" title=Rich Text\r\n", at)
        dialog.click(151, 62)
    finish(desktop, at, name, pid, 0)


def show(file: str):
    def read(desktop, start: str, name: str) -> None:
        at = len(desktop.output)
        pid = begin(desktop, start, name)
        title(desktop, f"{file} - qpdfview", at)
        with tempfile.TemporaryDirectory(prefix="wolfos-qt6-") as tmp:
            window = Window(Person(desktop, Path(tmp)), 600, HIGH)
            page = (10, 70, 580, HIGH - 24)
            area = (page[2] - page[0]) * (page[3] - page[1])
            # One line of text: the page is white, but for its letters.
            still("the page and its text", lambda: area - window.count(page, "ffffff"), lambda dark: 100 < dark < area // 20)
            window.press("ctrl", "q")
        finish(desktop, at, name, pid, 0)
    return read


WORK = {"linux sh /start.sh textedit": write, "linux sh /start.sh qpdfview /out.pdf": show("out"),
        "linux sh /start.sh qpdfview /home/print.pdf": show("print")}


def run(iso: Path, files: Path, cpus: int) -> str:
    *written, editor, reader = work(iso, files, cpus, "qt6", WORK, ("out.pdf", "home/print.pdf", "textedit.said", "qpdfview.said"), 256 << 20)
    for pdf in written:
        pages = len(re.findall(r"/Type\s*/Page\b", pdf))
        if not pdf.startswith("%PDF-1.") or not pdf.rstrip().endswith("%%EOF") or pages != 1:
            raise ValueError(f"{cpus} processors: a PDF file of {len(pdf)} letters and {pages} pages")
    for words in (editor, reader):
        *lines, end = words.splitlines()
        if end != "0" or [line for line in lines if not line.startswith(SAID)]:
            raise ValueError(f"{cpus} processors: a program said {words!r}")
    return f"PASS: {cpus} processors: Qt 6 programs as they were published: a text written and printed as PDF, both read, all memory given back"


if __name__ == "__main__":
    raise SystemExit(main(run))
