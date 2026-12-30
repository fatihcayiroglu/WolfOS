#!/usr/bin/env python3
"""Programs for macOS run on the desktop (WolfDarwin, ADR-0544).

`check` looks whether text, files, time, threads, signals and other processes are
as macOS has them; it is there with both ways to say what has to be put right in
a program when it starts. ripgrep and fd search the disk and jq reformats a file,
as they were published for macOS. A program that breaks its memory ends alone,
and `linux` does not take one for its own. On one processor and on two.

The processor has what every Intel Mac's has: the published programs use it
without asking.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import sys
import tempfile

from linux_programs import POEM
from mac_programs import PUBLISHED
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_linux_smoke import RECORD, drive
from wolffs_image import Volume

PROCESSOR = "qemu64,+rdrand,+rdseed,+ssse3,+sse4.1,+sse4.2,+popcnt,enforce"
PROGRAMS = ["check", "chained", "into", "crash", *(name for name, *_ in PUBLISHED)]
# What is run and how it ends.
RUNS = [
    ("mac check", 47),
    ("mac chained", 47),
    ("mac into found rg -n wol", 0),
    ("mac rg nothing poem", 1),
    ("mac into names fd check", 0),
    ("mac into made jq . record", 0),
    ("mac crash", 139),
    ("mac check", 47),
    ("mac nobody", 1),
    ("linux check", 126),
]


def run(iso: Path, programs: Path, cpus: int) -> str:
    where = f"{cpus} processors"
    with tempfile.TemporaryDirectory(prefix="wolfos-mac-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(64 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        for folder in ("data", "data/linux", "data/mac", *(f"data/mac/{name}" for name in ("bin", "home", "tmp"))):
            volume.mkdir(folder)
        for name in PROGRAMS:
            volume.put(f"data/mac/bin/{name}", (programs / name).read_bytes())
        volume.put("data/linux/check", (programs / "check").read_bytes())
        volume.put("data/mac/poem", POEM.encode())
        volume.put("data/mac/record", json.dumps(RECORD).encode())
        # QEMU takes the last count and processor it is given.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus), "-cpu", PROCESSOR])
        drive(desktop, RUNS, iso.with_suffix(f".mac-{cpus}.failed.ppm"), where)
        found, names, made = (volume.get(f"data/mac/{name}").decode() for name in ("found", "names", "made"))
    if found != "poem:1:one wolf\npoem:3:three wolves\n":
        raise ValueError(f"{where}: ripgrep found {found!r}")
    if names != "bin/check\n":
        raise ValueError(f"{where}: fd found {names!r}")
    if made != json.dumps(RECORD, indent=2) + "\n":
        raise ValueError(f"{where}: jq wrote {made!r}")
    return f"PASS: {where}: programs for macOS run, start others and end alone; ripgrep, fd and jq as they were published"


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
