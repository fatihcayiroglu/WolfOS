#!/usr/bin/env python3
"""QEMU acceptance for large files and full folders (ADR-0440).

On a blank emulated IDE disk, `disk install` is typed, then `disktest` writes
a 4 MiB file and 200 small ones into its folder and checks every byte, the
shell copies the large file, and `disk check` reads the whole volume. Started
again from the disk alone, the volume, now with more than 128 entries, mounts,
and `disktest check` and `disk check` find the same files; `disktest names`
makes, renames and removes files and folders of its own (ADR-0442). Port I/O only.
"""
from __future__ import annotations

from pathlib import Path
import re
import subprocess
import sys
import tempfile

from qemu_desktop_install_smoke import DISK_BYTES, boot, check

KIB, FILES = 4096, 200
#: What `disktest` wrote, its copy and the desktop's settings.
ON_DISK = FILES + 3
EXIT = re.compile(r"WOLFOS_APP_EXIT name=(\w+) pid=\d+ exit=(-?\d+) .* pmm_no_leak=([01])")
SAVED = re.compile(r"WOLFOS_APP_SAVED pid=\d+ path=data/disktest/(\S+) bytes=(\d+)")


CHANGED = re.compile(r"WOLFOS_APP_CHANGED pid=\d+ did=(\w+) path=data/disktest/(\S+)")
#: What `disktest names` does, in order (ADR-0442).
CHANGES = [("made_folder", "box"), ("removed", "box/new"), ("renamed", "kept"), ("renamed", "bag"),
           ("removed", "bag"), ("removed", "kept")]


def program(rows: list[str], runs: int = 1) -> None:
    ends = [match.groups() for row in rows if (match := EXIT.fullmatch(row))]
    if ends != [("disktest", "0", "1")] * runs:
        raise ValueError(f"disktest ended {ends}")


def first(rows: list[str]) -> None:
    check(rows, ["layout_us", "disk_install", "layout_us", "run", "cp", "disk_check", "poweroff"], None, None)
    program(rows)
    saved = [(match[1], int(match[2])) for row in rows if (match := SAVED.fullmatch(row))]
    if saved != [("large", KIB * 1024), *((f"small-{n}", 100 + n) for n in range(1, FILES + 1))]:
        raise ValueError(f"{len(saved)} files saved, the last {saved[-1:]}")


def second(rows: list[str]) -> None:
    check(rows, ["run", "run", "disk_check", "poweroff"], ("a", "0", "a", "0", "0"), ON_DISK)
    program(rows, 2)
    changes = [match.groups() for row in rows if (match := CHANGED.fullmatch(row))]
    if changes != CHANGES:
        raise ValueError(f"disktest changed {changes}")


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_storage_smoke.py ISO")
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-storage-") as tmp:
            disk = Path(tmp) / "disk.img"
            with disk.open("wb") as image:
                image.truncate(DISK_BYTES)
            done = "WOLFOS_APP_EXIT name=disktest "
            first(boot(disk, ["layout us", "disk install", "layout us", f"run disktest {KIB} {FILES}",
                              "cp data/disktest/large copy", "disk check"], cd=Path(sys.argv[1]).resolve(),
                       after={"run": done}))
            print(f"PASS: wrote and checked a {KIB} KiB file and {FILES} more, and copied the large one", flush=True)
            second(boot(disk, [f"run disktest check {KIB} {FILES}", "run disktest names", "disk check"], after={"run": done}))
            print(f"PASS: the {ON_DISK} files are whole on the next start; a program renamed and removed its own", flush=True)
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
