#!/usr/bin/env python3
"""QEMU acceptance for a disk with twelve thousand files (ADR-0535).

The desktop starts with them, reads, writes, copies, moves and deletes among
them, and WolfFiles shows their folder. The power goes right after a copy. What
is on the disk's image is then read by the kernel's own code on this host:
every file whole, and every change that was told of there. This proves nothing
about physical devices."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from wolffs_image import Volume

DISK_BYTES = 32 << 20
FILES = 12_000
# Each command starts and ends within this on a slow host too; one that
# looked at every entry for each of the others would not.
SECONDS = 20


def command(desktop, line: str, name: str) -> float:
    begun = time.monotonic()
    desktop.enter(line, f"WOLFOS_DESKTOP_COMMAND name={name}\r\n")
    took = time.monotonic() - begun
    if took > SECONDS:
        raise ValueError(f"`{line}` took {took:.1f} s")
    return took


def work(desktop) -> None:
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    slowest = max(
        command(desktop, "cp many/file11999 many/copy", "cp"),
        command(desktop, "mv many/file00000 first", "mv"),
        command(desktop, "rm many/file06000", "rm"),
        command(desktop, "mkdir many/folder", "mkdir"),
        command(desktop, "cp first many/folder/again", "cp"),
        command(desktop, "disk check", "disk_check"),
    )
    print(f"the slowest of six commands took {slowest:.1f} s", flush=True)


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-many-") as folder:
        root = Path(folder)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        volume.mkdir("many")
        volume.many("many", FILES)

        def run(part) -> None:
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk)])
            try:
                part(desktop)
            except BaseException:
                print(desktop.text()[-6000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        def whole(desktop) -> None:
            work(desktop)
            desktop.halt()

        def cut(desktop) -> None:
            command(desktop, "cp many/copy many/file06000", "cp")
            command(desktop, "disk sync", "disk_sync")
            # The last of the folder's files, opened from its window.
            command(desktop, "files many", "open")
            begun = len(desktop.output)
            for key in ("end", "ret"):
                desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": key}])
                time.sleep(0.5)
            desktop.wait("WOLFOS_DESKTOP_FILE_OPENED path=many/file11999 bytes=9 crc=ok", begun)
            # Not halted: the emulator is killed.

        run(whole)
        there = volume.check()
        run(cut)
        # The desktop keeps files of its own there too.
        if there < FILES + 4 or volume.check() != there + 1:
            raise ValueError(f"{there} entries, then {volume.check()}")
        for path, name in {"first": 0, "many/copy": 11_999, "many/folder/again": 0, "many/file06000": 11_999, "many/file11998": 11_998}.items():
            if volume.get(path) != f"file{name:05}".encode():
                raise ValueError(f"{path} is not what was written")
        print("PASS: a folder of twelve thousand files is worked in, and all are whole after the power was cut", flush=True)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_many_files_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
