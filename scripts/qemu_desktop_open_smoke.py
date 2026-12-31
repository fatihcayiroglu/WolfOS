#!/usr/bin/env python3
"""Programs for other systems are opened as any file is (ADR-0569).

On a disk made on this host are a program for Linux, one for Windows, one for macOS,
an application for macOS in its folder and a package signed by one whom the person
trusts. WolfFiles opens each by two clicks, and nobody says what runs it: the kernel's
reports do. The application looks at its own folder itself, and keeps what was chosen
in it for its next run. The package is only installed after the person said so. In
WolfTerminal `run FILE` and `open FILE` do the same. This proves nothing about physical
devices."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_linux_smoke import stranger
from qemu_desktop_mac_smoke import PROCESSOR
from qemu_desktop_questions_smoke import key
from qemu_desktop_session_smoke import BELOW_STATUS, CELL, FRAME_OFFSET
from wolffs_image import Volume
import wolfos_sign
import wolfpkg

DEN = Path(__file__).resolve().parent.parent / "tests/mac/den"
FOLDER = "programs"
# As WolfFiles lists them, folders first: a name, what it is started with and how it ends.
LISTED = [("Wolf Den.app", "mac", 52), ("a wolf", "linux", 42), ("b.exe", "win", 0), ("c-mac", "mac", 48), ("d.wpkg", "store", 0)]
CHOSEN = "data/mac/home/Library/Preferences/org.wolfos.den.plist"
CONTENTS = f"{FOLDER}/Wolf Den.app/Contents"


def press_row(desktop, row: int) -> None:
    """Two clicks on a row of WolfFiles, which has the whole screen."""
    def move(x: int, y: int) -> None:
        desktop.qmp.execute("input-send-event", events=[
            {"type": "rel", "data": {"axis": axis, "value": value}} for axis, value in (("x", x), ("y", y))])
        time.sleep(0.05)
    # No more at once than a mouse says in one message, or the rest comes with the next.
    for _ in range(16):
        move(-100, -100)
    x, y = FRAME_OFFSET[0] + 5 * CELL[0], BELOW_STATUS + FRAME_OFFSET[1] + CELL[1] // 2 + row * CELL[1]
    while x or y:
        step = min(x, 100), min(y, 100)
        move(*step)
        x, y = x - step[0], y - step[1]
    for down in (True, False, True, False):
        desktop.qmp.execute("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
        time.sleep(0.05)


def spawned(desktop, at: int, name: str) -> int:
    mark = f"WOLFOS_APP_SPAWN name={name} pid="
    desktop.wait(mark, at)
    begins = desktop.output.index(mark.encode(), at)
    desktop.wait("\r\n", begins)
    return int(desktop.output[begins + len(mark):].split()[0])


def ended(desktop, at: int, name: str, pid: int, status: int) -> None:
    mark = f"WOLFOS_APP_EXIT name={name} pid={pid} "
    desktop.wait(mark, at)
    begins = desktop.output.index(mark.encode(), at)
    desktop.wait("\r\n", begins)
    row = desktop.output[begins:].split(b"\r\n")[0].decode()
    if f" exit={status} " not in row or not row.endswith("pmm_no_leak=1"):
        raise ValueError(f"{name}: want {status}: {row}")


def use(desktop) -> None:
    def typed(line: str, name: str, status: int) -> None:
        desktop.deadline = time.monotonic() + 120
        at = len(desktop.output)
        desktop.enter(line, "WOLFOS_APP_SPAWN ")
        ended(desktop, at, name, spawned(desktop, at, name), status)

    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    desktop.enter("pkg trust ada", "WOLFOS_DESKTOP_COMMAND name=pkg\r\n")
    # A word more is the program's.
    typed(f"run {FOLDER}/b.exe wolf", "win", 0)
    typed(f"open {FOLDER}/c-mac", "mac", 48)
    desktop.enter(f"open {FOLDER}", "WOLFOS_DESKTOP_COMMAND name=open\r\n")
    time.sleep(1)
    key(desktop, "meta_l", "up")
    time.sleep(1)
    for n, (_, name, status) in enumerate(LISTED):
        desktop.deadline = time.monotonic() + 120
        at = len(desktop.output)
        press_row(desktop, 2 + n)
        pid = spawned(desktop, at, name)
        if name != "store":
            ended(desktop, at, name, pid, status)
    desktop.wait(f"WOLFOS_ASK pid={pid} program=store kind=Install ", at)
    if b"WOLFOS_PKG op=install" in desktop.output:
        raise ValueError("a package was installed before the person said so")
    key(desktop, "meta_l", "y")
    key(desktop, "left")
    key(desktop, "ret")
    desktop.wait("WOLFOS_PKG op=install name=graph version=1.2.3 publisher=chosen granted=0x0 previous=0x0\r\n", at)
    desktop.wait(f"WOLFOS_ANSWER pid={pid} kind=Install yes=1 value=0\r\n", at)
    # Its window stays, with the publishers' catalogs behind a button.
    time.sleep(1)
    key(desktop, "q")
    ended(desktop, at, "store", pid, 0)
    # The application again, with what it kept.
    desktop.deadline = time.monotonic() + 120
    at = len(desktop.output)
    press_row(desktop, 2)
    ended(desktop, at, "mac", spawned(desktop, at, "mac"), 53)
    text = desktop.text()
    for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
        if bad in text:
            raise ValueError(f"{bad} was reported")


def proof(iso: Path, linux: Path, windows: Path, mac: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-open-") as folder:
        root = Path(folder)
        disk = root / "disk.img"
        with disk.open("wb") as image:
            image.truncate(32 << 20)
        volume = Volume(disk, root)
        volume.format()
        for name in ("data", *(f"data/{kind}{within}" for kind in ("linux", "mac", "win") for within in ("", "/tmp", "/home")), FOLDER,
                     f"{FOLDER}/Wolf Den.app", CONTENTS, f"{CONTENTS}/MacOS", f"{CONTENTS}/Resources", *(f"{CONTENTS}/Resources/{part}" for part in ("en.lproj", "more"))):
            volume.mkdir(name)
        volume.put(f"{CONTENTS}/MacOS/den", (mac / "bundle").read_bytes())
        volume.put(f"{CONTENTS}/Info.plist", (DEN / "Info.plist").read_bytes())
        for name in ("poem.txt", "more/deep.txt", "en.lproj/Localizable.strings"):
            volume.put(f"{CONTENTS}/Resources/{name}", (DEN / name).read_bytes())
        for name, source in (("a wolf", linux / "check"), ("b.exe", windows / "throw.exe"), ("c-mac", mac / "throws")):
            volume.put(f"{FOLDER}/{name}", source.read_bytes())
        keys = root / "ada.pem"
        wolfos_sign.keygen(keys, False)
        volume.put("ada", wolfpkg.publisher(keys, "ada"))
        volume.put(f"{FOLDER}/d.wpkg", wolfpkg.pack(stranger(), "graph", "1.2.3", [], keys))
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk), "-cpu", PROCESSOR])
        try:
            use(desktop)
            # From WolfFiles back to where words are typed.
            desktop.qmp.execute("quit")
        except BaseException:
            print(desktop.text()[-6000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(".open.failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
        if volume.get("apps/graph.elf") != stranger():
            raise ValueError("another program than the package's was installed")
        if b"<integer>42</integer>" not in volume.get(CHOSEN):
            raise ValueError("what was chosen in the application is not on the disk")
    print("PASS: two clicks open programs for Linux, Windows and macOS, an application's folder and a package; `run` and `open` do too", flush=True)


def main() -> int:
    if len(sys.argv) != 5 or not Path(sys.argv[1]).is_file():
        print(f"usage: {sys.argv[0]} ISO LINUX WINDOWS MAC", file=sys.stderr)
        return 2
    try:
        proof(*map(Path, sys.argv[1:]))
    except (RuntimeError, TimeoutError, OSError, ValueError, wolfos_sign.SignError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
