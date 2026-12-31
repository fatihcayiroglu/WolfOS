#!/usr/bin/env python3
"""Windows programs run on the desktop (WolfBridge, ADR-0515, ADR-0518 and ADR-0545).

`check.exe` asks for what Windows programs rely on, `throw.exe` throws and
catches as C++ does. Then Ninja, as it was
published for Windows, builds tests/windows/hello with YASM, as that was: four
programs it starts and listens to. What comes out runs, and a second Ninja
finds nothing to do. 7-Zip, as it was published, packs two files and unpacks
them. Another program that is called win may not do what win
may. `solid.exe` draws with
Direct3D 11, reads what it drew, and turns a box in its window.
`play.exe` does what games do with the published SDL2.dll, on Direct3D 11 too. `gui.exe` checks windows, drawing, controls and settings,
and then says what a person does with its window by keys and mouse. In
Notepad2, as it was published, a program is written, saved, opened again and
shown in its colours. On one processor and on two.

Then all of it again with the same programs for 32-bit Windows, which `win32`
runs. Ninja, of which there is only one, starts YASM for the other width.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import struct
import sys
import tempfile
import time

import desktop_look as look
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
import terminal_keys
from wolffs_image import Volume

# Where the first window's inside is.
LEFT, TOP = look.PROGRAM
ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ["check.exe", "part.dll", "more.dll", "throw.exe", "solid.exe", "typed.exe", "play.exe", "plus.exe", "office.exe", "real.exe", "SDL2.dll", "ninja.exe", "yasm.exe", "gui.exe", "notepad2.exe", "7za.exe"]
# What is run, how it ends, and how those end that it starts.
RUNS = [
    ("win check", 0, [42]),
    ("win throw", 0, []),
    ("win solid", 0, []),
    ("win play", 0, []),
    ("win real", 0, []),
    ("win plus", 0, []),
    ("win office", 0, []),
    # Each part has a child, and one waits for Ctrl-C, which ends it.
    ("win typed", terminal_keys.END, [*[0] * 8, 0xC000013A, 0, 0, 0]),
    ("win yasm --version", 0, []),
    ("win ninja", 0, [0, 0, 0, 0]),
    ("win hello", 36, []),
    ("win ninja", 0, []),
    ("win nobody", 1, []),
    ("win 7za a wolf.7z check.exe part.dll", 0, []),
    ("win 7za x -oback wolf.7z", 0, []),
    # It throws its complaint, and catches it.
    ("win 7za nonsense", 7, []),
    ("apps/win.elf", 22, []),
    ("win gui", 0, []),
    ("win notepad2", 0, []),
    ("win notepad2 wolf.c", 0, []),
]
# There is no other Ninja, and what it builds is for 64 bits.
SHORT_RUNS = [(words if words in ("win ninja", "win hello") else words.replace("win ", "win32 ", 1), *rest) for words, *rest in RUNS]
# Each of the two gives the other what is for that one, and ends as it does.
RUNS += [("win32 throw", 0, [0]), ("open data/win/throw.exe", 0, [])]
SHORT_RUNS += [("win throw", 0, [0]), ("open data/win/throw.exe", 0, [0])]
# What gui.exe says by itself, and then of what is done in its window.
GROUPS = ["drawing", "windows", "menus", "controls", "dialogs", "system", "common", "sheets", "failed=0", "ready"]
# "wolf" is what was copied in gui.exe.
WRITTEN = "int wolf = 7;"
EXIT = re.compile(r"^WOLFOS_APP_EXIT name=win(?:32)? pid=(\d+) exit=(-?\d+) .*\bframes_freed=[1-9]\d* pmm_no_leak=1$", re.M)


def check(text: str, runs: list[tuple[str, int, list[int]]]) -> str | None:
    """Why `text` does not show each of `runs` ending as it should."""
    text = text.replace("\r", "")
    exits = {int(pid): int(code) for pid, code in EXIT.findall(text)}
    pid = 1
    for words, code, started in runs:
        want = [code, *started]
        got = [exits.get(pid + n) for n in range(len(want))]
        if got != want:
            return f"{words}: ended with {got}, not {want}"
        pid += len(want)
    if len(exits) != pid - 1:
        return f"{len(exits)} programs, not {pid - 1}"
    for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
        if bad in text:
            return f"{bad} in the log"
    return None




def stranger() -> bytes:
    """A WolfOS program that takes a page, asks for it to be executable, and
    ends with the error. Called win, it still is not the one that may."""
    code = bytes.fromhex(
        "b828000000 bf01000000 be03000000 31d2 cd80"  # MEM_MAP(1, read and write)
        "4889c7 b82a000000 be01000000 ba05000000 cd80"  # MEM_PROTECT(it, 1, read and execute)
        "f7d8 89c7 31f6 b809000000 cd80 0f0b"  # EXIT_STATUS(-what it answered)
    )
    place = 0x401000
    head = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\2\1\1", 2, 62, 1, place, 64, 0, 0, 64, 56, 1, 64, 0, 0)
    head += struct.pack("<IIQQQQQQ", 1, 5, 4096, place, place, len(code), len(code), 4096)
    return head.ljust(4096, b"\0") + code


KEYS = {" ": "spc", ";": "semicolon", "=": "equal", ".": "dot"}


class Person:
    """Who types and moves the mouse, and looks at the screen."""

    def __init__(self, desktop: Desktop, folder: Path):
        self.desktop, self.folder, self.at = desktop, folder, None

    def press(self, *held: str) -> None:
        keys = [{"type": "qcode", "data": key} for key in held]
        self.desktop.qmp.execute("send-key", keys=keys, **{"hold-time": 40})
        time.sleep(0.12)

    def write(self, words: str) -> None:
        for one in words:
            self.press(*(["shift"] if one.isupper() else []), KEYS.get(one, one.lower()))

    def send(self, *events: tuple[str, dict]) -> None:
        self.desktop.qmp.execute("input-send-event", events=[{"type": kind, "data": data} for kind, data in events])
        time.sleep(0.04)

    def move(self, x: int, y: int) -> None:
        if self.at is None:
            # The corner is where it surely gets.
            for _ in range(16):
                self.send(("rel", {"axis": "x", "value": -100}), ("rel", {"axis": "y", "value": -100}))
            self.at = (0, 0)
        while self.at != (x, y):
            step = [max(-100, min(100, to - at)) for to, at in zip((x, y), self.at)]
            self.send(("rel", {"axis": "x", "value": step[0]}), ("rel", {"axis": "y", "value": step[1]}))
            self.at = (self.at[0] + step[0], self.at[1] + step[1])

    def click(self, x: int, y: int, button: str = "left") -> None:
        self.move(x, y)
        for down in (True, False):
            self.send(("btn", {"down": down, "button": button}))
            time.sleep(0.1)

    def look(self) -> tuple[int, bytes]:
        """The screen: how wide it is, and its pixels, three bytes each."""
        shot = self.folder / "screen.ppm"
        self.desktop.qmp.execute("screendump", filename=str(shot))
        kind, size, most, pixels = shot.read_bytes().split(b"\n", 3)
        if (kind, most) != (b"P6", b"255"):
            raise ValueError("not a picture of the screen")
        return int(size.split()[0]), pixels


def colour(screen: tuple[int, bytes], x: int, y: int) -> str:
    at = (y * screen[0] + x) * 3
    return screen[1][at : at + 3].hex()


def count(screen: tuple[int, bytes], place: tuple[int, int, int, int], wanted: str) -> int:
    """How many pixels of `place` (left, top, right, bottom) are `wanted`."""
    left, top, right, bottom = place
    return sum(colour(screen, x, y) == wanted for y in range(top, bottom) for x in range(left, right))


def until(what: str, look, seconds: float = 20) -> None:
    """What is seen comes a little after what was done."""
    end = time.monotonic() + seconds
    while not look():
        if time.monotonic() > end:
            raise ValueError(f"not seen: {what}")
        time.sleep(0.3)


def use_gui(person: Person) -> str:
    """Use the window of gui.exe: what it has to have said."""
    desktop, said = person.desktop, ""

    def says(line: str, begun: int) -> None:
        nonlocal said
        said += f"GUI {line}\n"
        desktop.wait(f"path=data/win/gui.txt bytes={len(said)}\r\n", begun)

    for group in GROUPS:
        says(group, 0)
    # Its picture, the paper round it, and letters.
    until("its picture", lambda: colour(person.look(), LEFT + 60, TOP + 120) == "f0a030")
    screen = person.look()
    if colour(screen, LEFT + 12, TOP + 72) != "ffffff" or not 100 < count(screen, (LEFT + 129, TOP + 71, LEFT + 291, TOP + 101), "000000") < 2000:
        raise ValueError("gui.exe's window does not look as it should")
    begun = len(desktop.output)
    person.write("wolf")
    person.press("ctrl", "s")
    says("command=100 by=1 text=wolf", begun)
    begun = len(desktop.output)
    person.press("alt", "f")
    person.press("s")
    says("command=100 by=0 text=wolf", begun)
    # What is copied here is pasted in the next program.
    person.press("shift", "home")
    person.press("ctrl", "c")
    begun = len(desktop.output)
    person.click(LEFT + 211, TOP + 139)
    says("clicked", begun)
    begun = len(desktop.output)
    person.click(LEFT + 211, TOP + 139, "right")
    time.sleep(0.5)
    person.press("s")
    says("menu=100", begun)
    # Its dialog, by the mouse and then by keys.
    begun = len(desktop.output)
    person.click(LEFT + 254, TOP + 42)
    desktop.wait("title=Asking", begun)
    time.sleep(0.5)
    person.write("Ada")
    person.press("alt", "l")
    person.press("alt", "g")
    person.press("tab")
    person.press("down")
    person.press("ret")
    says("asked: name=Ada loud=1 green=1 list=0", begun)
    says("dialog=41", begun)
    begun = len(desktop.output)
    person.press("f5")
    desktop.wait("title=About", begun)
    time.sleep(0.5)
    person.press("n")
    says("box=7", begun)
    begun = len(desktop.output)
    person.press("ctrl", "o")
    desktop.wait("title=Choose one", begun)
    time.sleep(0.5)
    person.write("gui.exe")
    person.press("ret")
    says("file=1 C:\\gui.exe name at 3", begun)
    person.press("alt", "f4")
    return said


def use_solid(person: Person) -> None:
    """See solid.exe's box, turn it and close it; what it saw itself is in how it ends."""
    def front() -> bool:
        screen = person.look()
        places = [(100, 50, "ff0000"), (299, 50, "00ff00"), (100, 249, "0000ff"), (299, 249, "ffffff"), (150, 110, "ff8080"), (99, 50, "003366")]
        return all(colour(screen, LEFT + x, TOP + y) == wanted for x, y, wanted in places)

    until("the box", front)
    person.write(" ")
    # Its other sides are not lit.
    until("another side", lambda: colour(person.look(), LEFT + 171, TOP + 64) == "400000")
    until("the box again", front)
    person.press("alt", "f4")


def use_play(person: Person) -> None:
    """See what play.exe drew with SDL, and move its square by a key and the mouse."""
    person.desktop.wait("path=data/win/play.txt bytes=5\r\n", 0)

    def drawn(square: int) -> bool:
        screen = person.look()
        places = [(25, 25, "ff8000"), (110, 30, "ff0000"), (150, 30, "00ff00"), (60, 110, "1020b0"), (150, 150, "ffffff"), (230, 116, "ff0000"), (5, 5, "204060"),
                  (square, 170, "ffffff"), (square + 19, 189, "ffffff"), (square - 1, 180, "204060"), (square + 20, 180, "204060")]
        return all(colour(screen, LEFT + x, TOP + y) == wanted for x, y, wanted in places)

    until("SDL's picture", lambda: drawn(10))
    person.press("right")
    until("its square further right", lambda: drawn(60))
    person.click(LEFT + 200, TOP + 60)
    until("its square where it was clicked", lambda: drawn(200))
    person.press("alt", "f4")


def write_with_notepad2(person: Person) -> None:
    desktop = person.desktop
    begun = len(desktop.output)
    time.sleep(1)
    before, after = WRITTEN.split("wolf")
    person.write(before)
    person.press("ctrl", "v")
    person.write(after)
    person.press("ctrl", "s")
    desktop.wait("title=Save As", begun)
    time.sleep(0.5)
    person.write("wolf.c")
    person.press("ret")
    desktop.wait(f"path=data/win/wolf.c bytes={len(WRITTEN)}\r\n", begun)
    time.sleep(1)
    person.press("alt", "f4")


def read_with_notepad2(person: Person) -> None:
    # A word of the language and a number, in the colours of its scheme.
    text = (LEFT - 1, TOP + 19, LEFT + 291, TOP + 69)
    until("the word in its colour", lambda: count(person.look(), text, "0a246a") > 10)
    until("the number in its colour", lambda: count(person.look(), text, "ff0000") > 5)
    person.press("alt", "f4")


ACTIONS = {"win solid": use_solid, "win play": use_play, "win gui": use_gui, "win notepad2": write_with_notepad2, "win notepad2 wolf.c": read_with_notepad2}


def run(iso: Path, programs: Path, cpus: int, short: bool) -> str:
    runs, where = (SHORT_RUNS, programs / "x86") if short else (RUNS, programs)
    files = [(programs if name == "ninja.exe" else where) / name for name in PROGRAMS]
    sources = sorted((ROOT / "tests/windows/hello").iterdir())
    with tempfile.TemporaryDirectory(prefix="wolfos-windows-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(32 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        # Their own colours (ADR-0629): scripts/qemu_desktop_look_smoke.py has the others.
        volume.put("settings.conf", b"programs=own\n")
        volume.mkdir("apps")
        volume.put("apps/win.elf", stranger())
        volume.mkdir("data")
        volume.mkdir("data/win")
        for path in [*files, *sources]:
            volume.put(f"data/win/{path.name}", path.read_bytes())
        # QEMU takes the last count it is given.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus)])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            pid, person, said = 1, Person(desktop, Path(tmp)), ""
            for words, _, started in runs:
                desktop.deadline = time.monotonic() + 60
                begun = len(desktop.output)
                name = "win32" if words.startswith("win32 ") else "win"
                if words.endswith(" typed"):
                    terminal_keys.type_in(desktop, f"run {words}", name, terminal_keys.WINDOWS)
                elif use := ACTIONS.get(words.replace("win32 ", "win ", 1)):
                    desktop.deadline += 60
                    desktop.enter(f"run {words}", f"WOLFOS_APP_WINDOW pid={pid} ")
                    said = use(person) or said
                    desktop.wait(f"WOLFOS_APP_EXIT name={name} pid={pid} ", begun)
                else:
                    desktop.enter(words if words.startswith("open ") else f"run {words}", f"WOLFOS_APP_EXIT name={name} pid={pid} ")
                desktop.wait("pmm_no_leak", begun)
                pid += 1 + len(started)
            desktop.deadline = time.monotonic() + 30
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            text = desktop.text()
        except Exception:
            print(desktop.text()[-4000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()
        built, wrote = volume.get("data/win/hello.exe"), volume.get("data/win/wolf.c")
        back = [volume.get(f"data/win/back/{name}") for name in ("check.exe", "part.dll")]
        packed = len(volume.get("data/win/wolf.7z"))
        heard = volume.get("data/win/gui.txt").decode()
    kind = f"{cpus} processors, {32 if short else 64} bits"
    if problem := check(text, runs):
        print(text[-6000:], file=sys.stderr)
        raise ValueError(f"{kind}: {problem}")
    if len(built) != 0x800 or built[:2] != b"MZ" or b"Built inside WolfOS by Ninja and YASM\r\n" not in built:
        raise ValueError(f"{kind}: hello.exe is not what its sources say")
    if back != [(where / name).read_bytes() for name in ("check.exe", "part.dll")] or not 0 < packed < sum(map(len, back)):
        raise ValueError(f"{kind}: 7-Zip gave {[len(b) for b in back]} bytes back from {packed}")
    if heard != said:
        raise ValueError(f"{kind}: gui.exe said {heard!r}, not {said!r}")
    if wrote != WRITTEN.encode():
        raise ValueError(f"{kind}: Notepad2 wrote {wrote!r}")
    return f"PASS: {kind}: Windows programs run, Ninja built one with YASM, and windows are used by keys and mouse"


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO PROGRAMS", file=sys.stderr)
        return 2
    try:
        with ThreadPoolExecutor(2) as pool:
            for line in pool.map(lambda kind: run(Path(sys.argv[1]), Path(sys.argv[2]), *kind), [(1, False), (2, False), (1, True), (2, True)]):
                print(line, flush=True)
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
