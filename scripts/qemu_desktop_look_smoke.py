#!/usr/bin/env python3
"""Programs for Linux, Windows and macOS in the desktop's colours (ADR-0629).

One program each of GTK 3, Qt 5, Windows' controls and AppKit's is started with the
dark theme, the light one with another accent, and high contrast, and with `programs=own`
as it is elsewhere. What is counted are the colours of `user/sdk/rust/look.rs`; no
program is changed for it. The others' smokes run with `programs=own`: what they compare
is what those programs look like on their own systems.

usage: qemu_desktop_look_smoke.py ISO GTK QT WINDOWS MAC [PICTURES]"""
from __future__ import annotations

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import time

from mac_windows import LEFT, TOP
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_windows_smoke import Person, stranger, until
from wolffs_image import Volume

#: What the smokes of single programs have in `settings.conf`.
OWN = b"programs=own\n"
#: `settings.conf`, and the ground, a field, the ink and the accent there.
LOOKS = {
    "dark": (b"theme=dark\n", "181f2c", "10151f", "ebf0f7", "f5a742"),
    "light": (b"theme=light\naccent=pine\n", "f8fafc", "eef2f7", "171f2c", "117048"),
    "strong": (b"contrast=1\n", "000000", "000000", "ffffff", "ffff00"),
    "own": (OWN, None, None, None, None),
}
#: Windows' controls are light but with high contrast: programs write black.
WINDOWS = {"dark": ("f0f0f0", "ffffff", "000000", "965200"), "light": ("f0f0f0", "ffffff", "000000", "117048")}
#: How each is started, how large its window is at least, and the keys for a menu, one entry
#: of which is chosen then.
PROGRAMS = {
    "gtk": ("linux gtk3-widget-factory", (600, 500), []),
    "qt": ("linux sh /start.sh textedit", (400, 300), ["alt-f"]),
    "windows": ("win gui", (300, 180), ["alt-f"]),
    "mac": ("mac kit", (300, 200), []),
}


def fill(volume: Volume, kind: str, files: Path) -> None:
    volume.mkdir("data")
    if kind == "windows":
        volume.mkdir("apps")
        volume.put("apps/win.elf", stranger())
        volume.mkdir("data/win")
        volume.put("data/win/gui.exe", (files / "gui.exe").read_bytes())
    elif kind == "mac":
        for folder in ("data/mac", "data/mac/bin"):
            volume.mkdir(folder)
        volume.put("data/mac/bin/kit", (files / "kit").read_bytes())
    else:
        volume.mkdir("data/linux")
        for path in sorted(files.rglob("*")):
            place = f"data/linux/{path.relative_to(files)}"
            volume.mkdir(place) if path.is_dir() else volume.put(place, path.read_bytes())


def colours(person: Person, size: tuple[int, int]) -> Counter:
    """How often each colour is in the window."""
    wide, pixels = person.look()
    all_of = Counter()
    for y in range(TOP, TOP + size[1]):
        row = pixels[(y * wide + LEFT) * 3:(y * wide + LEFT + size[0]) * 3]
        all_of.update(row[x:x + 3].hex() for x in range(0, len(row), 3))
    return all_of


def problem(kind: str, how: str, seen: Counter, size: tuple[int, int]) -> str | None:
    """What is not as it should be in a window with these colours."""
    _, ground, field, ink, accent = LOOKS[how]
    all_of = size[0] * size[1]
    share = lambda colour: seen[colour] * 100 / all_of
    if how == "own":
        ours = {colour: share(colour) for _, *three in LOOKS.values() for colour in three if colour not in (None, "000000", "ffffff")}
        return next((f"{colour} is {part:.1f}% of it" for colour, part in ours.items() if part > 0.5), None)
    if kind == "windows" and how in WINDOWS:
        ground, field, ink, accent = WINDOWS[how]
    if min(share(ground), share(field)) < 1 or share(ground) + share(field) < 40:
        return f"{share(ground):.1f}% of it is the ground {ground} and {share(field):.1f}% the field {field}: {seen.most_common(6)}"
    if share(ink) < 0.05:
        return f"nothing is written in {ink}: {seen.most_common(6)}"
    if share(accent) < 0.02:
        return f"nothing has the accent {accent}: {seen.most_common(6)}"
    return None


def run(iso: Path, kind: str, how: str, files: Path, pictures: Path | None) -> str:
    start, size, menu = PROGRAMS[kind]
    with tempfile.TemporaryDirectory(prefix="wolfos-look-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(192 << 20 if kind == "qt" else 96 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        volume.put("settings.conf", LOOKS[how][0])
        fill(volume, kind, files)
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", "2", "-m", "1G"])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.deadline = time.monotonic() + 120
            if kind == "gtk":
                desktop.enter("run linux glib-compile-schemas /usr/share/glib-2.0/schemas", "WOLFOS_APP_EXIT ")
            desktop.enter(f"run {start}", "WOLFOS_APP_WINDOW ")
            person, wrong = Person(desktop, Path(tmp)), ["nothing yet"]
            if menu:
                time.sleep(12 if kind == "qt" else 4)
                desktop.qmp.keys(*menu)
                desktop.qmp.keys("down")

            def right() -> bool:
                wrong[0] = problem(kind, how, colours(person, size), size)
                return wrong[0] is None

            try:
                until("the colours", right, 60 if how != "own" else 20)
            except (ValueError, TimeoutError):
                raise ValueError(f"{kind}, {how}: {wrong[0]}") from None
            finally:
                if pictures:
                    desktop.qmp.execute("screendump", filename=str(pictures.resolve() / f"{kind}-{how}.ppm"))
        finally:
            desktop.stop()
    return f"PASS: {kind}, {how}"


def main() -> int:
    if len(sys.argv) not in (6, 7):
        print(__doc__, file=sys.stderr)
        return 2
    iso, *folders = map(Path, sys.argv[1:])
    pictures = folders[4] if len(folders) == 5 else None
    if pictures:
        pictures.mkdir(exist_ok=True)
    tasks = [(kind, how, files) for how in LOOKS for kind, files in zip(PROGRAMS, folders)]
    failed = False
    with ThreadPoolExecutor(2) as pool:
        for task in [pool.submit(run, iso, *task, pictures) for task in tasks]:
            try:
                print(task.result(), flush=True)
            except (ValueError, OSError, TimeoutError, RuntimeError) as error:
                print(f"FAIL: {error}", file=sys.stderr, flush=True)
                failed = True
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
