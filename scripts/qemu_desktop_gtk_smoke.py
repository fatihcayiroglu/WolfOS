#!/usr/bin/env python3
"""GTK 3 programs run on the desktop as Ubuntu published them (WolfLinux, ADR-0563).

One compiles the settings the others read. In the editor a person types, drags a word
to another place, saves the text by GTK's own dialog, which lists the folder, and closes
it: the file is then on the disk, and the editor complained of nothing. The other shows
all of GTK's controls; a switch and a list are used. On one processor and on two.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import time

import desktop_look as look
from linux_windows import LEFT, TOP
from mac_windows import FRONT, Window
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_linux_smoke import check
from qemu_desktop_session_smoke import wait_for
from qemu_desktop_windows_smoke import Person, until
from terminal_keys import begin, finish
from wolffs_image import Volume

SCHEMAS = "linux glib-compile-schemas /usr/share/glib-2.0/schemas"
# As it is typed, and once its first word was dragged behind the second.
TYPED = "write wolves "
TEXT = "wolves write "
# A line of the title of a window that is as high as the screen lets it, below the
# round corners.
TITLE = look.STATUS_H + look.TITLE_H // 2
# Inside a window as large as the screen.
WIDE = 1278


def title(desktop, words: str, at: int) -> int:
    """The process that has the window called `words`, once it is there."""
    end = f" title={words}\r\n"
    desktop.wait(end, at)
    row = desktop.output[:desktop.output.index(end.encode(), at)].rsplit(b"\n", 1)[-1].decode()
    return int(row.split("WOLFOS_APP_WINDOW pid=")[1].split()[0])


def compile_settings(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    finish(desktop, at, name, begin(desktop, start, name), 0)


def still(what: str, look, right, seconds: float = 2):
    """Wait until what `look` sees is `right` and has not changed for so long: what it is."""
    last, since = None, 0.0

    def rests() -> bool:
        nonlocal last, since
        now = look()
        if now != last:
            last, since = now, time.monotonic()
        return right(now) and time.monotonic() - since > seconds

    until(what, rests, 60)
    return last


def carry(window: Window, seen: tuple[int, int, int, int], line: int, by: int) -> None:
    """Drag the first word of the `line`, at the left, to its end by way of a place a
    little below: while it is there, something of it is `seen`."""
    window.press("ctrl", "home")
    # The mouse is another device than the keys: it waits until all is chosen.
    first = (0, line - 8, 14, line + 8)
    with window.changes("what is chosen", first):
        for _ in TYPED.split(" ")[0] + " ":
            window.press("shift", "right")
    # Qt's cursor blinks at its end, so only what has the colour of the choice counts.
    ground = window.part(first)[0][:3].hex()
    still("the word chosen", lambda: window.count((0, line - 8, window.wide, line + 8), ground), bool, 1)
    person = window.person
    with window.changes("what is dragged", seen):
        person.move(window.left + 17, window.top + line)
        person.send(("btn", {"button": "left", "down": True}))
        person.move(window.left + by, window.top + line + 9)
    person.move(window.left + 200, window.top + line)
    # Only what the program has said it takes is dropped: until it has, letting go
    # ends the drag. Nothing on the screen tells.
    time.sleep(1)
    # Where it came from is free once it was moved.
    with window.changes("what was dropped", first):
        person.send(("btn", {"button": "left", "down": False}))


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
            window.write(TYPED)
        carry(window, (124, 46, 170, 60), 35, 111)
        window.press("ctrl", "s")
        desktop.wait(" title=Save As\r\n", at)
        # The folder is listed, and the keys go to the name.
        dialog = Window(window.person, 1096, look.whole_window(800), LEFT + 40, look.SCREEN_TOP)
        rows = (160, 130, 400, 300)
        still("the folder's files", lambda: dialog.count(rows, "ffffff"), lambda white: 0.8 < white / (240 * 170) < 0.999)
        with dialog.changes("the file's name", (60, 12, 300, 40)):
            dialog.write("note")
        # GTK offers names for a moment, and Enter then only puts them away.
        still("the files again", lambda: dialog.part(rows), lambda _: True)
        dialog.press("ret")
        saved = f"WOLFOS_APP_SAVED pid={editor} path=data/linux/note bytes={len(TEXT)}\r\n".encode()
        try:
            wait_for(desktop.proc, desktop.output, saved, time.monotonic() + 15, at)
        except TimeoutError:
            # On a slow machine they came after that moment, and took this one too.
            dialog.press("ret")
            wait_for(desktop.proc, desktop.output, saved, desktop.deadline, at)
        window.in_front()
        window.press("ctrl", "q")
    finish(desktop, at, name, pid, 0)


def across(person: Person) -> tuple[int, int]:
    """Where the title of the window in front begins and ends."""
    wide, pixels = person.look()
    row = pixels[TITLE * wide * 3:(TITLE + 1) * wide * 3]
    there = [x for x in range(wide) if row[x * 3:x * 3 + 3].hex() == FRONT]
    return (there[0], there[-1] + 1) if there else (0, 0)


def use_controls(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    title(desktop, "gtk3-widget-factory", at)
    with tempfile.TemporaryDirectory(prefix="wolfos-gtk-") as tmp:
        person = Person(desktop, Path(tmp))
        # It makes itself wider a few times as its texts come, at any moment, and what
        # is to be clicked moves with it. As large as the screen it stays where it is.
        person.press("meta_l", "up")
        left, right = still("the controls", lambda: across(person), lambda ends: ends[1] - ends[0] == WIDE)
        window = Window(person, right - left, look.whole_window(800), left, look.SCREEN_TOP)
        with window.changes("what is typed", (12, 238, 150, 262)):
            window.click(250, 250)
            window.write("wolf")
        # A menu, which is a surface of its own, and what is chosen there.
        under, chosen = (12, 330, 124, 348), (18, 284, 60, 304)
        without, before = window.part(under), window.part(chosen)
        with window.changes("the list", under):
            window.click(100, 294)
        window.press("down")
        window.press("ret")
        until("the window without the list", lambda: window.part(under) == without)
        until("what was chosen", lambda: window.part(chosen) != before)
        with window.changes("the second page", (12, 70, 340, 500)):
            window.click((right - left) // 2, 23)
        window.press("alt", "f4")
    finish(desktop, at, name, pid, 0)


WORK = {SCHEMAS: compile_settings, "linux sh /edit.sh": edit, "linux gtk3-widget-factory": use_controls}


def work(iso: Path, files: Path, cpus: int, kind: str, tasks: dict, kept: tuple[str, ...], size: int = 96 << 20) -> list[str]:
    """Do the `tasks`, each with the words that start its program: what the files `kept` have."""
    with tempfile.TemporaryDirectory(prefix="wolfos-gtk-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(size)
        volume = Volume(image, Path(tmp))
        volume.format()
        # Their own colours (ADR-0629): scripts/qemu_desktop_look_smoke.py has the others.
        volume.put("settings.conf", b"programs=own\n")
        for folder in ("data", "data/linux"):
            volume.mkdir(folder)
        for path in sorted(files.rglob("*")):
            place = f"data/linux/{path.relative_to(files)}"
            volume.mkdir(place) if path.is_dir() else volume.put(place, path.read_bytes())
        # They draw from many libraries at once: more memory than the smallest machine's.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus), "-m", "1G"])
        picture = iso.with_suffix(f".{kind}-{cpus}.failed.ppm")
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            for words, use in tasks.items():
                use(desktop, f"run {words}", "linux")
            desktop.deadline = time.monotonic() + 30
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            text = desktop.text()
        except Exception:
            print(desktop.text()[-4000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(picture.resolve()))
            raise
        finally:
            desktop.stop()
        if problem := check(text, [(words, 0) for words in tasks]):
            print(text[-6000:], file=sys.stderr)
            raise ValueError(f"{cpus} processors: {problem}")
        # A PDF is not all text.
        return [volume.get(f"data/linux/{name}").decode(errors="replace") for name in kept]


def run(iso: Path, files: Path, cpus: int) -> str:
    saved, said = work(iso, files, cpus, "gtk", WORK, ("note", "edit.said"))
    if saved != TEXT:
        raise ValueError(f"{cpus} processors: the editor saved {saved!r}")
    if not said.endswith("\n0\n") and said != "0\n" or "CRITICAL" in said or "WARNING" in said:
        raise ValueError(f"{cpus} processors: the editor said {said!r}")
    return f"PASS: {cpus} processors: GTK 3 programs as they were published: a text typed, dragged and saved, controls used, all memory given back"


def main(run=run) -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO FILES", file=sys.stderr)
        return 2
    try:
        with ThreadPoolExecutor(2) as pool:
            for line in pool.map(lambda cpus: run(Path(sys.argv[1]), Path(sys.argv[2]), cpus), (1, 2)):
                print(line, flush=True)
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
