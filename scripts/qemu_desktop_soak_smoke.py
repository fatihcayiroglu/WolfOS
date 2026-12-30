#!/usr/bin/env python3
"""The desktop keeps working, and gives everything back, however long it runs
(ADR-0547).

A person's work, again and again, in an order made from a number that is printed:
programs that end well, that are stopped by the processor or by hand, with
windows, with children, with memory of their own, that write files, large ones in
the place of others; files copied, renamed, thrown away and brought back; windows
opened, moved between and closed.
After each round nothing runs and what was written is removed, and as much memory
and as much of the disk have to be free as after the second round, when all that
is only made once was made. At the end every file on the disk is read. The last round has to be about as
quick as the first ones.

It says nothing about a physical machine, nor about longer than it ran.
"""
from __future__ import annotations

from pathlib import Path
import random
import re
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from wolffs_image import Volume

MEMORY = re.compile(r"^WOLFOS_DESKTOP_MEMORY free_frames=(\d+) volume_free_kib=(\d+)$", re.M)
BAD = ("WOLFOS_PANIC", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_BAD_FRAME", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR", "WOLFOS_DEVICE_FAULT")
# Programs that end by themselves, and how.
ENDING = [("hello", 0), ("heap", 0), ("reader docs/readme.txt", 0), ("note again and again", 0), ("cinfo", 0), ("simd", 0),
          ("family", 0), ("calc 5 km in mi", 0), ("ls docs", 0), ("rinfo", 0), ("disktest 64 3", 0), ("today", 0), ("fault", None)]
# What they leave in data/, and the folders there.
MADE = {"disktest": ("disktest", "disktest/large", "disktest/small-1", "disktest/small-2", "disktest/small-3"), "note": ("note", "note/note.txt")}
# Programs with a window, which Alt+F4 closes.
SHOWING = ["paint", "gallery", "cube", "plot", "calc"]
# Of a disk of 64 MiB: what is left are some large files.
FILLED = 57 << 20


def steady(free: list[tuple[int, int]], took: list[float]) -> str | None:
    """Why the rounds do not show that all was given back in time."""
    if len(free) < 3:
        return f"only {len(free)} rounds"
    for part, what in enumerate(("frames", "KiB of the disk")):
        # The disk has nothing that is made once: the first round counts.
        since = 1 - part
        settled = free[since][part]
        if lost := [(n + 1, settled - now[part]) for n, now in enumerate(free) if n > since and now[part] < settled]:
            return f"{what} are missing after rounds (round, how many): {lost}"
    usual = sorted(took[:5])[len(took[:5]) // 2]
    last = sorted(took[-3:])[1]
    return f"a round took {last:.1f} s at the end, and {usual:.1f} s at first" if last > 3 * usual + 5 else None


class Work:
    def __init__(self, desktop: Desktop, order: random.Random):
        self.desktop, self.order, self.programs = desktop, order, 0
        self.made: set[str] = set()

    def keys(self, *held: str) -> None:
        self.desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": key} for key in held])

    def command(self, line: str, name: str | None = None) -> None:
        self.desktop.enter(line, f"WOLFOS_DESKTOP_COMMAND name={name or line.split()[0]}\r\n")

    def end(self, name: str, pid: int, status: int | None = None) -> None:
        marker = f"WOLFOS_APP_EXIT name={name} pid={pid} exit="
        self.desktop.wait(marker)
        at = self.desktop.output.index(marker.encode())
        self.desktop.wait("\r\n", at)
        row = self.desktop.output[at:].split(b"\r\n")[0].decode()
        if not row.endswith("pmm_no_leak=1") or status is not None and not row.startswith(f"{marker}{status} "):
            raise ValueError(f"wanted {status}: {row}")
        self.programs += 1

    def ending(self) -> None:
        line, status = self.order.choice(ENDING)
        self.end(line.split()[0], self.desktop.start(line, allow=False), status)
        self.made.update(MADE.get(line.split()[0], ()))

    def showing(self) -> None:
        name = self.order.choice(SHOWING)
        pid = self.desktop.start(name, allow=False)
        self.desktop.wait(f"WOLFOS_APP_WINDOW pid={pid} ")
        time.sleep(self.order.random() / 2)
        self.keys("alt", "f4")
        self.end(name, pid)

    def stopped(self) -> None:
        """Several at once, then stopped in another order."""
        running = [(name, self.desktop.start(name, allow=False)) for name in self.order.sample(["spin", "pingd", "spin", "spin"], 3)]
        self.order.shuffle(running)
        for name, pid in running:
            self.desktop.enter(f"kill {pid}", f"WOLFOS_APP_EXIT name={name} pid={pid} exit=")
            self.end(name, pid)

    def files(self) -> None:
        self.command("mkdir soak")
        self.command("cp docs/readme.txt soak/one")
        self.command("cp soak/one soak/two")
        self.command("mv soak/two soak/three")
        self.command("cat soak/three")
        self.command("rm soak/one")
        self.command("rm soak/three")
        self.command("rm soak")

    def large(self) -> None:
        """Files over 1 MiB, which go to the disk a part at a time (ADR-0532):
        one is removed before another, and a larger one takes its place and more.
        FILLED leaves so little that there is no better one."""
        def write(kib: int) -> None:
            self.end("disktest", self.desktop.start(f"disktest {kib} 3", allow=False), 0)

        size = self.order.randrange(1500, 2800)
        for kib, name in [(size, "first"), (self.order.randrange(1100, 2500), "second")]:
            write(kib)
            self.command(f"mv data/disktest/large {name}")
        self.command("rm first")
        write(size + self.order.randrange(300, 1100))
        self.command("disk check", "disk_check")
        self.command("rm second")
        self.made.update(MADE["disktest"])

    def windows(self) -> None:
        for app in self.order.sample(["settings", "files", "monitor"], 2):
            self.command(app, "open")
            self.keys("alt", "f4")
            time.sleep(0.3)

    def round(self) -> tuple[int, int]:
        """Everything, in some order. How many frames and KiB of the disk are
        free then."""
        parts = [self.ending] * 6 + [self.showing] * 2 + [self.stopped, self.files, self.large, self.windows]
        self.order.shuffle(parts)
        for part in parts:
            part()
        # `rm` takes no folder with something in it: the files first.
        for path in sorted(self.made, reverse=True):
            self.command(f"rm data/{path}")
        self.made.clear()
        begun = self.desktop.enter("mem", "WOLFOS_DESKTOP_MEMORY free_frames=")
        self.desktop.wait("\r\n", self.desktop.output.index(b"free_frames=", begun))
        frames, disk = MEMORY.findall(self.desktop.output[begun:].decode(errors="replace").replace("\r", ""))[0]
        return int(frames), int(disk)


def soak(iso: Path, seconds: float, number: int) -> str:
    with tempfile.TemporaryDirectory(prefix="wolfos-soak-") as tmp:
        root = Path(tmp)
        image = root / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(64 << 20)
        volume = Volume(image, root)
        volume.format()
        volume.mkdir("docs")
        volume.put("docs/readme.txt", b"One line.\nAnd another one.\n" * 40)
        volume.put("docs/filled", random.Random(number).randbytes(FILLED))
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(image)])
        free, took = [], []
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            work = Work(desktop, random.Random(number))
            begun = time.monotonic()
            while len(free) < 3 or time.monotonic() - begun < seconds:
                at = time.monotonic()
                desktop.deadline = at + 180
                free.append(work.round())
                took.append(time.monotonic() - at)
                if len(free) % 10 == 0:
                    print(f"{len(free)} rounds, {work.programs} programs, {free[-1][0]} frames and {free[-1][1]} KiB of the disk free, {took[-1]:.1f} s", flush=True)
            desktop.halt()
        except Exception:
            print(desktop.text()[-6000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(".failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
        text = desktop.text()
        for bad in BAD:
            if bad in text:
                raise ValueError(f"{bad} in the log")
        if problem := steady(free, took):
            raise ValueError(problem)
        entries = volume.check()
        return (f"PASS: {len(free)} rounds in {sum(took):.0f} s, {work.programs} programs; free frames and KiB of the disk {free[1]} "
                f"after the second and {free[-1]} after the last; its {entries} files and folders are read")


def main() -> int:
    if not 2 <= len(sys.argv) <= 4:
        print(f"usage: {sys.argv[0]} ISO [MINUTES [NUMBER]]", file=sys.stderr)
        return 2
    minutes = float(sys.argv[2]) if len(sys.argv) > 2 else 3
    number = int(sys.argv[3]) if len(sys.argv) > 3 else random.randrange(1 << 32)
    print(f"the order is made from {number}", flush=True)
    try:
        print(soak(Path(sys.argv[1]), minutes * 60, number))
    except (OSError, ValueError, RuntimeError, TimeoutError, subprocess.SubprocessError) as error:
        print(f"FAIL: {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
