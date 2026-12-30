#!/usr/bin/env python3
"""Linux programs run on the desktop (WolfLinux, ADR-0541).

`check` asks for what Linux programs rely on: once with the C library in it, and
once with the GNU C library beside it, which its own loader finds and places.
ripgrep and fd search the disk, and jq, which can only run at one address,
reformats a file, all as they were published. A program that breaks its memory
ends alone, and another WolfOS program that is called linux may not do what
linux may. On one processor and on two.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import struct
import sys
import tempfile
import time

from linux_programs import LOADER
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from wolffs_image import Volume

ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ["check", "dcheck", "into", "crash", "rg", "fd", "jq"]
POEM = b"one wolf\ntwo dogs\nthree wolves\n"
RECORD = {"name": "kurt", "count": [1, 2.5, None], "own": {"yes": True}}
# What is run and how it ends.
RUNS = [
    ("linux check", 42),
    ("linux dcheck", 42),
    ("linux into found rg -n wol", 0),
    ("linux rg nothing poem", 1),
    ("linux into names fd check", 0),
    ("linux into made jq . record", 0),
    ("linux crash", 139),
    ("linux check", 42),
    ("linux nobody", 1),
    ("apps/linux.elf", 22),
]
EXIT = re.compile(r"^WOLFOS_APP_EXIT name=linux pid=(\d+) exit=(-?\d+) .*\bframes_freed=[1-9]\d* pmm_no_leak=1$", re.M)


def check(text: str, runs: list[tuple[str, int]]) -> str | None:
    """Why `text` does not show each of `runs` ending as it should."""
    text = text.replace("\r", "")
    exits = {int(pid): int(code) for pid, code in EXIT.findall(text)}
    for pid, (words, code) in enumerate(runs, 1):
        if exits.get(pid) != code:
            return f"{words}: ended with {exits.get(pid)}, not {code}"
    if len(exits) != len(runs):
        return f"{len(exits)} programs, not {len(runs)}"
    for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
        if bad in text:
            return f"{bad} in the log"
    return None


def stranger() -> bytes:
    """A WolfOS program that asks for a page at 4 MiB and ends with the error.
    Called linux, it still is not the one that may."""
    code = bytes.fromhex(
        "b828000000 bf01000000 be03000000 ba00004000 cd80"  # MEM_MAP(1, read and write, 0x400000)
        "f7d8 89c7 31f6 b809000000 cd80 0f0b"  # EXIT_STATUS(-what it answered)
    )
    place = 0x401000
    head = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\2\1\1", 2, 62, 1, place, 64, 0, 0, 64, 56, 1, 64, 0, 0)
    head += struct.pack("<IIQQQQQQ", 1, 5, 4096, place, place, len(code), len(code), 4096)
    return head.ljust(4096, b"\0") + code


def run(iso: Path, programs: Path, cpus: int) -> str:
    with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(64 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        for folder in ("apps", "data", "data/linux", *(f"data/linux/{name}" for name in ("bin", "lib", "lib64", "home", "tmp", "lib/x86_64-linux-gnu"))):
            volume.mkdir(folder)
        volume.put("apps/linux.elf", stranger())
        for name in PROGRAMS:
            volume.put(f"data/linux/bin/{name}", (programs / name).read_bytes())
        for library in sorted((programs / "lib").iterdir()):
            place = LOADER.strip("/") if library.name == Path(LOADER).name else f"lib/x86_64-linux-gnu/{library.name}"
            volume.put(f"data/linux/{place}", library.read_bytes())
        volume.put("data/linux/poem", POEM)
        volume.put("data/linux/record", json.dumps(RECORD).encode())
        # QEMU takes the last count it is given.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus)])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            for pid, (words, _) in enumerate(RUNS, 1):
                desktop.deadline = time.monotonic() + 120
                begun = len(desktop.output)
                desktop.enter(f"run {words}", f"WOLFOS_APP_EXIT name=linux pid={pid} ")
                desktop.wait("pmm_no_leak", begun)
            desktop.deadline = time.monotonic() + 30
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            text = desktop.text()
        except Exception:
            print(desktop.text()[-4000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()
        found, names, made = (volume.get(f"data/linux/{name}").decode() for name in ("found", "names", "made"))
    if problem := check(text, RUNS):
        print(text[-6000:], file=sys.stderr)
        raise ValueError(f"{cpus} processors: {problem}")
    if found != "poem:1:one wolf\npoem:3:three wolves\n":
        raise ValueError(f"{cpus} processors: ripgrep found {found!r}")
    if sorted(names.split()) != ["bin/check", "bin/dcheck"]:
        raise ValueError(f"{cpus} processors: fd found {names!r}")
    if made != json.dumps(RECORD, indent=2) + "\n":
        raise ValueError(f"{cpus} processors: jq wrote {made!r}")
    return f"PASS: {cpus} processors: Linux programs run, with the C library in them and beside them, as published, and end alone"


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
