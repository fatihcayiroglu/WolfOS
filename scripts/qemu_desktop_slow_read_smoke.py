#!/usr/bin/env python3
"""QEMU acceptance for files that are read while the desktop goes on (ADR-0481).

A program is installed on an IDE disk and copied. Then, with the disk held to
eight reads a second, the program is started, a file copied, and one shown and
given up with Ctrl-C. Each takes the disk a while, and the kernel's own account
says how long it held the desktop at once.

QEMU's disk only: this proves nothing about a physical one.
"""
import argparse
import pathlib
import re
import sys
import tempfile
import time

from qemu_desktop_slow_disk_smoke import DISK_BYTES, KEYS, boot, enter

RATE = 8


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("iso", type=pathlib.Path)
    iso = parser.parse_args().iso
    with tempfile.TemporaryDirectory() as folder:
        work = pathlib.Path(folder)
        image = work / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        plain = f"file={image},format=raw"

        def first(guest):
            enter(guest, "disk format", "disk_format")
            enter(guest, "install hello")
            enter(guest, "cd apps")
            for copy in "ab":
                enter(guest, f"cp hello.elf {copy}")

        boot(iso, work, "first", plain, first)
        elf = image.read_bytes().count(b"\x7fELF")
        waits = []

        def reading(guest):
            enter(guest, "cd apps")
            # Each of these files is read for the first time in this boot.
            for line, until in (("run hello.elf", "WOLFOS_APP_EXIT name=hello"), ("cp a m", None)):
                start = guest.mark()
                enter(guest, line, seconds=60)
                waits.append(guest.held)
                if until:
                    guest.wait(until, start, 60)
            # Ctrl-C gives one up, and the next command runs at once.
            start = guest.mark()
            for c in "cat b":
                guest.press(KEYS.get(c, c))
            guest.press("ret")
            guest.press("ctrl", "c")
            enter(guest, "pwd", seconds=5)
            if "COMMAND name=cat" in guest.text[start:]:
                raise ValueError("a command given up ran after all")

        text = boot(iso, work, "reading", f"{plain},throttling.iops-read={RATE}", reading)
        said = re.search(r"WOLFOS_DISK_QUEUE .* reads=(\d+) .* held_ms=(\d+) held_total_ms=(\d+)", text)
        if image.read_bytes().count(b"\x7fELF") != elf + 1:
            raise ValueError("the copy is not on the image")
        if min(waits) < 0.3 or int(said[2]) > 200:
            raise ValueError(f"the disk took {waits} s: {said[0]}")
        print(f"PASS: a slow disk took {max(waits):.1f} s for a file and held the desktop for {said[2]} ms at most", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
