#!/usr/bin/env python3
"""Windows programs run on the desktop (WolfBridge, ADR-0515).

`check.exe` asks for what Windows programs rely on. Then Ninja, as it was
published for Windows, builds tests/windows/hello with YASM, as that was: four
programs it starts and listens to. What comes out runs, and a second Ninja
finds nothing to do. On one processor and on two.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from wolffs_image import Volume

ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ["check.exe", "part.dll", "more.dll", "ninja.exe", "yasm.exe"]
# What is run, how it ends, and how those end that it starts.
RUNS = [
    ("win check", 0, [42]),
    ("win yasm --version", 0, []),
    ("win ninja", 0, [0, 0, 0, 0]),
    ("win hello", 36, []),
    ("win ninja", 0, []),
    ("win nobody", 1, []),
]
EXIT = re.compile(r"^WOLFOS_APP_EXIT name=win pid=(\d+) exit=(-?\d+) .*\bframes_freed=[1-9]\d* pmm_no_leak=1$", re.M)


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


def run(iso: Path, programs: Path, cpus: int) -> str:
    sources = sorted((ROOT / "tests/windows/hello").iterdir())
    with tempfile.TemporaryDirectory(prefix="wolfos-windows-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(32 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        volume.mkdir("data")
        volume.mkdir("data/win")
        for path in [*(programs / name for name in PROGRAMS), *sources]:
            volume.put(f"data/win/{path.name}", path.read_bytes())
        # QEMU takes the last count it is given.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus)])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            pid = 1
            for words, _, started in RUNS:
                desktop.deadline = time.monotonic() + 60
                begun = len(desktop.output)
                desktop.enter(f"run {words}", f"WOLFOS_APP_EXIT name=win pid={pid} ")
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
        built = volume.get("data/win/hello.exe")
    if problem := check(text, RUNS):
        print(text[-6000:], file=sys.stderr)
        raise ValueError(f"{cpus} processors: {problem}")
    if len(built) != 0x800 or built[:2] != b"MZ" or b"Built inside WolfOS by Ninja and YASM\r\n" not in built:
        raise ValueError(f"{cpus} processors: hello.exe is not what its sources say")
    return f"PASS: {cpus} processors: Windows programs run, and Ninja built one with YASM that runs too"


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO PROGRAMS", file=sys.stderr)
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
