#!/usr/bin/env python3
"""Normal desktop: the time of day, and damage on the disk (ADR-0433).

QEMU's clock chip starts 25 seconds before 2027 in UTC and runs with the
guest. A blank disk becomes the volume. Built-in `today` saves the local time
it is told, in UTC and then in each zone the user sets, and the lines are read
from the disk's image here. Then one bit of a saved file is flipped in the
image: `disk check`, which passed before, must report it."""
import argparse
from datetime import datetime, timedelta
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import Qmp, wait_for
from qemu_desktop_vfs_smoke import keys as plain_keys, run_app
from qemu_wolfdisplay_dual_head_smoke import connected_loopback

START = datetime(2026, 12, 31, 23, 59, 35)
SAID = re.compile(rb"([A-Z][a-z]+day) (\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)")
BASE = re.compile(rb"WOLFOS_DESKTOP_CLOCK unix=(\d+)\r\n")


def keys(text):
    """As a US keyboard types it."""
    held = {"+": "shift-equal", ":": "shift-semicolon"}
    return tuple(held.get(name, name) for name in plain_keys(text))


def said(image, known):
    """The one day and time in the disk's image that is not among `known`,
    its day name right."""
    found = {row.group().decode() for row in SAID.finditer(image)} - known
    if len(found) != 1:
        raise ValueError(f"expected one new date, got {found}")
    line = found.pop()
    known.add(line)
    day, at = line.split(" ", 1)
    at = datetime.strptime(at, "%Y-%m-%d %H:%M:%S")
    if at.strftime("%A") != day:
        raise ValueError(f"{at} is not a {day}")
    return at


def check_times(times, zones, spent):
    """Each time is START in its zone and later by no more than `spent`
    seconds, in the order they were said."""
    since = [(at - START - timedelta(minutes=zone)).total_seconds() for at, zone in zip(times, zones, strict=True)]
    if since != sorted(since) or since[0] < 0 or since[-1] > spent + 1:
        raise ValueError(f"times {since} s after the start, within {spent:.0f} s")
    return since


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    args = parser.parse_args()
    host, guest = connected_loopback()
    out = bytearray()
    proc = None
    try:
        with tempfile.TemporaryFile() as errors, tempfile.TemporaryDirectory() as folder:
            disk = Path(folder) / "disk.img"
            disk.write_bytes(bytes(8 << 20))
            began = time.monotonic()
            proc = subprocess.Popen(
                ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
                 "-rtc", f"base={START.isoformat()},clock=vm",
                 "-vga", "std", "-cdrom", str(args.iso.resolve()), "-boot", "d",
                 "-device", "piix3-ide,id=ide", "-drive", f"file={disk},format=raw,if=none,id=vol",
                 "-device", "ide-hd,drive=vol,bus=ide.0,unit=0",
                 "-nic", "none", "-serial", "stdio", "-monitor", "none",
                 "-display", "none", "-no-reboot",
                 "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}",
                 "-mon", "chardev=wolfqmp,mode=control"],
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors,
                pass_fds=(guest.fileno(),),
            )
            guest.close()
            deadline = time.monotonic() + 150
            qmp = Qmp(host, deadline)
            wait_for(proc, out, b"focus=terminal\r\n", deadline)
            if len(BASE.findall(out)) != 1:
                raise ValueError("the clock chip was not read once at the start")

            def command(text, name):
                start = len(out)
                qmp.keys(*keys(text))
                wait_for(proc, out, f"WOLFOS_DESKTOP_COMMAND name={name}\r\n".encode(), deadline, start)

            command("layout us", "layout_us")
            command("disk format", "disk_format")
            times, known = [], set()

            def today():
                pid = len(times) + 1
                run_app(proc, qmp, out, deadline, f"run today {pid}.txt", pid, "today", 0)
                times.append(said(disk.read_bytes(), known))

            today()
            command("date zone +05:45", "date")
            today()
            # Past midnight in UTC: a new year on the guest's own count.
            while time.monotonic() - began < 45:
                time.sleep(1)
            command("date zone -09:30", "date")
            today()
            since = check_times(times, (0, 345, -570), time.monotonic() - began)
            command("disk check", "disk_check")
            image = disk.read_bytes()
            at = image.index(times[1].strftime("%A ").encode())
            with open(disk, "r+b") as raw:
                raw.seek(at)
                raw.write(bytes([image[at] ^ 1]))
            command("disk check", "disk_check_damaged")
            print(f"PASS: {', '.join(map(str, times))}: {since} s after the clock started, in UTC, +05:45 and -09:30; disk check found the flipped bit")
            return 0
    except (OSError, ValueError, RuntimeError, TimeoutError) as error:
        print(f"FAIL: {error}\n{out[-3000:].decode(errors='replace')}", file=sys.stderr)
        return 1
    finally:
        guest.close()
        host.close()
        if proc is not None:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    sys.exit(main())
