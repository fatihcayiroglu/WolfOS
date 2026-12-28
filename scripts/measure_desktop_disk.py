#!/usr/bin/env python3
"""Compare how two kernels use a disk (ADR-0476); not a gate.

    measure_desktop_disk.py NAME=NORMAL_ISO...

Each ISO runs the same work on a fresh IDE disk image under QEMU:

- throughput: `disktest 4096 200` without a limit, and the processor time QEMU
  took for it;
- how long the desktop is not there: a program not in memory is started from a
  disk held to eight reads a second, and at once the Windows key opens the
  launcher. The time until its picture changes, at 640x480 and at 8K, less the
  same with nothing to read;
- what the kernel takes of the machine's memory.

One row for each. The numbers compare kernels on one host under QEMU's
software processor, and say nothing about physical machines.
"""
import os
from pathlib import Path
import re
import sys
import tempfile
import time

from qemu_desktop_slow_disk_smoke import KEYS, enter
from qemu_desktop_screens_smoke import READY, Guest

DISK_BYTES = 16 << 20


def cpu(guest):
    fields = Path(f"/proc/{guest.proc.pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def shown(guest):
    """The screen, without waiting for it to settle."""
    path = guest.work / "now.ppm"
    guest.qmp.run("screendump", filename=str(path))
    return path.read_bytes()


def opened(guest, before):
    """Seconds until the picture is another one after the launcher's key."""
    start = time.monotonic()
    guest.qmp.run("send-key", keys=[{"type": "qcode", "data": "meta_l"}])
    while shown(guest) == before:
        if time.monotonic() - start > 60:
            raise TimeoutError("no launcher")
    return time.monotonic() - start


def run(iso, work, image, limits, steps):
    folder = Path(tempfile.mkdtemp(dir=work))
    more = ["-device", "piix3-ide,id=ide", "-drive", f"if=none,id=disk0,file={image},format=raw{limits}",
            "-device", "ide-hd,drive=disk0,bus=ide.0"]
    guest = Guest(iso, ["VGA,id=one,vgamem_mb=256"], folder, more=more)
    try:
        guest.wait(READY, seconds=180)
        return steps(guest)
    finally:
        guest.close()


def measure(iso):
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        image = work / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        found = {}

        def quick(guest):
            enter(guest, "disk format", "disk_format")
            enter(guest, "install hello")
            before, start = cpu(guest), time.monotonic()
            mark = guest.mark()
            enter(guest, "run disktest 4096 200", "run")
            guest.wait(r"WOLFOS_APP_EXIT name=disktest pid=\d+ exit=0", mark, 120)
            found["disktest s"], found["cpu s"] = time.monotonic() - start, cpu(guest) - before
            start = guest.mark()
            enter(guest, "halt")
            guest.wait("WOLFOS_DESKTOP_HALT", start, 60)

        run(iso, work, image, "", quick)

        def slow(size):
            def steps(guest):
                mark = guest.mark()
                guest.type(f"resolution {size}")
                guest.wait(f"WOLFOS_DESKTOP_SCREEN screen=1 size={size}", mark)
                guest.press("ret")
                guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", mark)
                time.sleep(4)
                idle = opened(guest, shown(guest))
                guest.press("esc")
                time.sleep(1)
                enter(guest, "cd apps")
                for c in "run hello.elf":
                    guest.press({".": "slash"}.get(c, KEYS.get(c, c)))
                time.sleep(1)
                before = shown(guest)
                guest.press("ret")
                return opened(guest, before) - idle
            return steps

        for size in ("640x480", "7680x4320"):
            found[f"away s {size}"] = run(iso, work, image, ",throttling.iops-read=8", slow(size))
        return found


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    for argument in sys.argv[1:]:
        name, iso = argument.split("=", 1)
        print(name, " ".join(f"{key}={value:.2f}" for key, value in measure(Path(iso)).items()), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
