#!/usr/bin/env python3
"""What programs of other systems cost when they open, and when nobody uses them (ADR-0567).

One each made with Qt, GTK, the Windows kit and WolfDarwin's AppKit. The kernel says what
each used of the processor until its window stood still, how much of it in ten seconds in
which nothing happened, and how much memory it had. A program that waits must not work: a
loop that asks again and again would show here, and so would memory that only grows.
The time is that of QEMU's processor, and nothing about a physical machine.
"""
from __future__ import annotations

from pathlib import Path
import re
import sys
import tempfile
import time

from mac_windows import LEFT, TOP
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_gtk_smoke import SCHEMAS, compile_settings, title
from qemu_desktop_windows_smoke import Person
from terminal_keys import finish
from wolffs_image import Volume

USE = re.compile(rb"WOLFOS_APP_USE pid=\d+ name=\S+ now=(\d+) ticks=(\d+) syscalls=(\d+) frames=(\d+)\r")
SPAWNED = re.compile(rb"^WOLFOS_APP_SPAWN name=\S+ pid=(\d+) ", re.M)
SECONDS, TICKS = 10, 100
# The words that start each, its window's title, and the most it may use: ticks of the
# processor to open, of a hundred while it waits, calls a second then, and MiB of memory.
PROGRAMS = {
    "linux sh /start.sh textedit": ("example.html - Rich Text", 1500, 3, 40, 60),
    "linux sh /edit.sh": ("(Untitled)", 700, 3, 40, 60),
    "win notepad2.exe": ("Untitled - Notepad2-mod", 150, 3, 200, 20),
    "mac controlgallery": ("libui Control Gallery", 500, 3, 40, 25),
}


def used(desktop, pid: int) -> tuple[int, ...]:
    """What `ps` tells of a process: the tick, and its ticks, calls and frames."""
    at = len(desktop.output)
    desktop.enter("ps", "WOLFOS_DESKTOP_COMMAND name=ps\r\n")
    desktop.wait(f"WOLFOS_APP_USE pid={pid} ", at)
    begins = desktop.output.index(f"WOLFOS_APP_USE pid={pid} ".encode(), at)
    desktop.wait("\r\n", begins)
    return tuple(map(int, USE.match(bytes(desktop.output), begins).groups()))


def rest(desktop, person: Person, words: str) -> tuple[int, float, int, int, int]:
    """Open one and leave it alone: ticks to open, ticks of a hundred and calls a second
    while it waits, frames, and how many more those became meanwhile."""
    at = len(desktop.output)
    desktop.deadline = time.monotonic() + 120
    desktop.enter(f"run {words} &", "WOLFOS_APP_SPAWN name=")
    # The rest of that line may still be on its way.
    desktop.wait(" frames=", desktop.output.index(b"WOLFOS_APP_SPAWN name=", at))
    shell = int(SPAWNED.search(bytes(desktop.output), at)[1])
    pid = title(desktop, PROGRAMS[words][0], at)
    person.press("alt", "tab")
    # At rest once it used next to nothing for two seconds, or it never is.
    before = used(desktop, pid)
    for _ in range(20):
        time.sleep(2)
        now = used(desktop, pid)
        if now[1] - before[1] <= (now[0] - before[0]) // 20:
            break
        before = now
    opened = now[1]
    time.sleep(SECONDS)
    then = used(desktop, pid)
    span = then[0] - now[0]
    # Its title bar, left of the terminal.
    person.click(LEFT + 60, TOP - 10)
    time.sleep(1)
    person.press("alt", "f4")
    finish(desktop, at, words.split()[0], shell, 0)
    return opened, 100 * (then[1] - now[1]) / span, TICKS * (then[2] - now[2]) // span, then[3], then[3] - now[3]


def judge(words: str, cost: tuple[int, float, int, int, int]) -> str | None:
    """Why that is too much."""
    _, open_most, idle_most, calls_most, memory_most = PROGRAMS[words]
    opened, idle, calls, frames, more = cost
    for what, is_, most in (("ticks to open", opened, open_most), ("% while it waits", idle, idle_most),
                            ("calls a second while it waits", calls, calls_most), ("MiB", frames / 256, memory_most), ("more frames after a while", more, 0)):
        if is_ > most:
            return f"{words}: {is_:.1f} {what}, at most {most}"
    return None


def run(iso: Path, folders: dict[str, list[Path]]) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-cost-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(256 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        volume.mkdir("data")
        made = set()
        for kind, sources in folders.items():
            files = {str(path.relative_to(source)): path for source in sources for path in source.rglob("*")}
            for name, path in [("", sources[0]), *sorted(files.items())]:
                place = f"data/{kind}/{name}".rstrip("/")
                if path.is_file():
                    volume.put(place, path.read_bytes())
                elif place not in made:
                    volume.mkdir(place)
                    made.add(place)
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", "2", "-m", "1G"])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            compile_settings(desktop, f"run {SCHEMAS}", "linux")
            person = Person(desktop, Path(tmp))
            wrong = []
            for words in PROGRAMS:
                cost = rest(desktop, person, words)
                print(f"{words}: opened with {cost[0]} ticks, waits with {cost[1]:.1f}% and {cost[2]} calls a second, {cost[3] / 256:.1f} MiB and {cost[4]} frames", flush=True)
                if problem := judge(words, cost):
                    wrong.append(problem)
            desktop.deadline = time.monotonic() + 30
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
        except Exception:
            print(desktop.text()[-4000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(".cost.failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
    if wrong:
        raise ValueError("; ".join(wrong))


def main() -> int:
    if len(sys.argv) != 6:
        print(f"usage: {sys.argv[0]} ISO QT GTK WINDOWS MAC", file=sys.stderr)
        return 2
    qt, gtk, windows, mac = map(Path, sys.argv[2:])
    try:
        run(Path(sys.argv[1]), {"linux": [qt, gtk], "win": [windows], "mac": [mac]})
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print("PASS: programs of other systems open and wait at the price they had")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
