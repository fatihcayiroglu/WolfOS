#!/usr/bin/env python3
"""What a person drags goes from one window to another, whatever system its program is for
(ADR-0585).

A program for Linux, one for Windows and one for macOS each give a text and a file, and take
both; each gets what each gives, itself too, and what is let go beside them goes nowhere.
Files come from WolfFiles as well. A program finds the file it was given at the path it was
told, reads it, and writes down what it got. This proves nothing about physical devices."""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_mac_smoke import PROCESSOR
from qemu_desktop_open_smoke import spawned
from qemu_desktop_windows_smoke import Person, until
from terminal_keys import finish
from wolffs_image import Volume

END = 46
RED, BLUE, GREEN = (bytes.fromhex(one) for one in ("cc2020", "2040cc", "20a040"))
# What runs each, its title, where its files are, and what it gives; as WolfFiles lists them.
PROGRAMS = {
    "linux": ("linux", "Linux drags", "data/linux", "linux kurdu ığ"),
    "mac": ("mac", "Mac drags", "data/mac", "mac kurdu ığ"),
    "windows": ("win", "Windows drags", "data/win", "windows kurdu ığ"),
}
FILE = "kurt şarkı.txt"
FOLDER = "drags"
POEM = "dağ, WolfFiles'tan"
# The first row of what WolfFiles lists.
LISTED = (60, 631)
ROW = 10
# Where their windows are put: they are 240 across, and the Mac's is 160 high.
PLACES = {"linux": (40, 420), "windows": (320, 420), "mac": (600, 420)}


class Window:
    """One of the three, found by its colours."""

    def __init__(self, person: Person, name: str, others: list[Window]):
        self.person, self.name, self.taken, self.said = person, name, 0, []
        taken = [(one.left, one.top) for one in others]
        self.left, self.top = self.seen(lambda place: place not in taken)
        # Take it by its title to its place, which it reaches a little later.
        x, y = PLACES[name]
        drag(person, (self.left + 60, self.top - 10), (x + 60, y - 10))
        # The pointer would hide some of it.
        person.move(1000, 700)
        time.sleep(0.5)
        self.left, self.top = self.seen(lambda place: abs(place[0] - x) < 16 and abs(place[1] - y) < 16)

    def seen(self, wanted) -> tuple[int, int]:
        """Where the one of the three is that is `wanted`, by its colours."""
        def look() -> bool:
            wide, pixels = self.person.look()
            for y in range(len(pixels) // (wide * 3) - 60):
                line = pixels[y * wide * 3:(y + 1) * wide * 3]
                at = line.find(RED * 120 + BLUE * 120)
                while at >= 0:
                    if at % 3 == 0 and wanted((at // 3, y)) and pixels[((y - 1) * wide + at // 3) * 3:][:3] != RED:
                        found.append((at // 3, y))
                        return True
                    at = line.find(RED * 120 + BLUE * 120, at + 1)
            return False
        found: list[tuple[int, int]] = []
        until(f"the window of {self.name}", look)
        return found[0]

    def right(self) -> bytes:
        """The colour of what takes."""
        wide, pixels = self.person.look()
        at = ((self.top + 5) * wide + self.left + 235) * 3
        return pixels[at:at + 3]

    def got(self, what: str) -> None:
        self.said.append(what)
        self.taken += 1
        until(f"{self.name} with {what!r}", lambda: self.right() == (GREEN if self.taken % 2 else BLUE))


def drag(person: Person, start: tuple[int, int], *way: tuple[int, int]) -> None:
    person.move(*start)
    person.send(("btn", {"button": "left", "down": True}))
    for at in way:
        person.move(*at)
        time.sleep(0.1)
    person.send(("btn", {"button": "left", "down": False}))


def use(desktop, folder: Path) -> dict[str, list[str]]:
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    desktop.enter(f"open {FOLDER}", "WOLFOS_DESKTOP_COMMAND name=open\r\n")
    time.sleep(1)
    person, windows, began = Person(desktop, folder), {}, {}
    for n, (name, (system, title, *_)) in enumerate(PROGRAMS.items()):
        at, desktop.deadline = len(desktop.output), time.monotonic() + 60
        for _ in range(2):
            person.click(LISTED[0], LISTED[1] + n * ROW)
        began[name] = at, system, spawned(desktop, at, system)
        desktop.wait(f" title={title}\r\n", at)
        windows[name] = Window(person, name, list(windows.values()))
    for target in windows.values():
        drag(person, (LISTED[0], LISTED[1] + len(PROGRAMS) * ROW), (target.left + 60, target.top + 40), (target.left + 180, target.top + 50))
        target.got(f"file {POEM}")
    for source in windows.values():
        x, y = source.left, source.top
        for kind, down in (("text", 25), ("file", 75)):
            for target in windows.values():
                # Over the part that takes nothing first.
                drag(person, (x + 60, y + down), (target.left + 60, target.top + 40), (target.left + 180, target.top + 50))
                target.got(f"{kind} {PROGRAMS[source.name][3]}")
                source.said.append("gave")
        drag(person, (x + 60, y + 25), (x + 60, y - 200))
        source.said.append("kept")
        time.sleep(0.5)
    # What Windows' older programs know is files alone.
    mac, old = windows["mac"], windows["windows"]
    old.said.append("old")
    person.click(old.left + 180, old.top + 50, "right")
    drag(person, (mac.left + 60, mac.top + 25), (old.left + 60, old.top + 40), (old.left + 180, old.top + 75))
    # Who gave it only learns that a window has it, not that this one makes nothing of it.
    mac.said.append("gave")
    time.sleep(0.5)
    drag(person, (mac.left + 60, mac.top + 75), (old.left + 60, old.top + 40), (old.left + 180, old.top + 75))
    old.got(f"file {PROGRAMS['mac'][3]}")
    mac.said.append("gave")
    # The text and the table of the Mac's window, which is higher.
    drag(person, (windows["linux"].left + 60, windows["linux"].top + 25), (mac.left + 60, mac.top + 130))
    windows["linux"].said.append("gave")
    drag(person, (windows["windows"].left + 60, windows["windows"].top + 25), (mac.left + 180, mac.top + 122))
    windows["windows"].said.append("gave")
    time.sleep(1)
    # With one row more the table is higher, and begins that much further up.
    drag(person, (mac.left + 140, mac.top + 110), (mac.left + 60, mac.top + 155), (mac.left + 100, mac.top + 158))
    time.sleep(1)
    for name, window in windows.items():
        (at, system, pid), desktop.deadline = began[name], time.monotonic() + 60
        person.click(window.left + 60, window.top - 10)
        person.press("alt", "f4")
        finish(desktop, at, system, pid, END)
    text, row = PROGRAMS["linux"][3], PROGRAMS["windows"][3]
    mac.said += [f"words {text}{row}", f"rows {row},kar,orman"]
    return {name: window.said for name, window in windows.items()}


def run(iso: Path, programs: list[Path], cpus: int) -> str:
    where = f"{cpus} processors"
    with tempfile.TemporaryDirectory(prefix="wolfos-drag-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(64 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        for name in ("data", *(f"data/{kind}{within}" for kind in ("linux", "win", "mac") for within in ("", "/bin", "/home", "/tmp"))):
            volume.mkdir(name)
        volume.mkdir(FOLDER)
        for name, program in zip(PROGRAMS, programs):
            # Windows knows its programs by their names.
            volume.put(f"{FOLDER}/{name}{'.exe' if name == 'windows' else ''}", program.read_bytes())
        volume.put(f"{FOLDER}/şiir.txt", POEM.encode())
        for _, _, root, text in PROGRAMS.values():
            volume.put(f"{root}/home/{FILE}", text.encode())
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus), "-cpu", PROCESSOR])
        desktop.deadline = time.monotonic() + 120
        try:
            said = use(desktop, Path(tmp))
            text = desktop.text()
            for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
                if bad in text:
                    raise ValueError(f"{where}: {bad} was reported")
            desktop.qmp.execute("quit")
        except BaseException:
            print(desktop.text()[-3000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(f".drag-{cpus}.failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
        for name, want in said.items():
            got = volume.get(f"{PROGRAMS[name][2]}/home/got").decode().splitlines()
            if got != want:
                raise ValueError(f"{where}: {name} had {got}, not {want}")
    return f"PASS: {where}: text and files are dragged between windows of programs for Linux, Windows and macOS"


def main() -> int:
    if len(sys.argv) != 5:
        print(f"usage: {sys.argv[0]} ISO LINUX WINDOWS MAC", file=sys.stderr)
        return 2
    linux, windows, mac = map(Path, sys.argv[2:])
    try:
        with ThreadPoolExecutor(2) as pool:
            for line in pool.map(lambda cpus: run(Path(sys.argv[1]), [linux / "drags", mac / "drags", windows / "drags.exe"], cpus), (1, 2)):
                print(line, flush=True)
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
