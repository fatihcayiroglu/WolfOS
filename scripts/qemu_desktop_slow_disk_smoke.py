#!/usr/bin/env python3
"""QEMU acceptance for saves a slow disk gets later (ADR-0471).

One 8 MiB image on the normal ISO's IDE disk goes through these boots:

1. formatted, and a program installed on it;
2. with a disk held to 8 writes a second, the program is copied four times:
   the desktop takes command after command while the disk is still busy, and
   `disk sync` returns once the image has them;
3. copied again and the power cut with writes still waiting;
4. whole by `disk check`, with everything synced before;
5. the disk refuses every superblock, after the save was promised: the desktop
   says so, writes nothing more, and still reads;
6. whole again, with what was there before the refusals.

QEMU's disk only: this proves nothing about a physical one.
"""
import argparse
import pathlib
import re
import sys
import tempfile
import time

from qemu_desktop_screens_smoke import KEYS, READY, Guest

DISK_BYTES = 8 << 20
RATE = 2
SLOW = f",throttling.iops-write={RATE}"


def enter(guest, line, name=None, seconds=30):
    start = guest.mark()
    for c in line:
        guest.press({".": "slash"}.get(c, KEYS.get(c, c)))
    entered = time.monotonic()
    guest.press("ret")
    guest.wait(rf"WOLFOS_DESKTOP_COMMAND name={name or line.split()[0]}\s", start, seconds)
    guest.held = time.monotonic() - entered
    return start


def boot(iso, work, name, drive, steps, dies=False, fails=False):
    folder = work / name
    folder.mkdir()
    more = ["-device", "piix3-ide,id=ide", "-drive", f"if=none,id=disk0,{drive}", "-device", "ide-hd,drive=disk0,bus=ide.0"]
    guest = Guest(iso, ["VGA,id=one"], folder, more=more)
    try:
        guest.wait(READY, seconds=180)
        steps(guest)
        if not dies:
            start = enter(guest, "halt")
            guest.wait("WOLFOS_DESKTOP_HALT", start, 60)
        if ("WOLFOS_DISK_FAILED" in guest.text) != fails or "WOLFOS_DESKTOP_ERROR" in guest.text:
            raise ValueError("the disk or the desktop said an error" if not fails else "the disk's failure was not said")
        return guest.text
    except Exception:
        print(f"{name}:\n{guest.text[-5000:]}")
        raise
    finally:
        guest.close()


def files(text):
    return int(text.split("WOLFOS_DESKTOP_FILES volume=wolffs storage=disk ")[1].split("files=")[1].split()[0])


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

        boot(iso, work, "first", plain, first)
        elf = image.read_bytes().count(b"\x7fELF")
        held = []

        def slow(guest):
            enter(guest, "cd apps")
            for copy in "abde":
                enter(guest, f"cp hello.elf {copy}")
                held.append(guest.held)
            enter(guest, "disk sync", "disk_sync", 120)
            if image.read_bytes().count(b"\x7fELF") != elf + 4:
                raise ValueError("a copy is not on the image after disk sync")

        text = boot(iso, work, "slow", plain + SLOW, slow)
        said = re.search(r"WOLFOS_DISK_QUEUE writes=(\d+) flushes=\d+ promised=(\d+) ", text)
        # The first second's writes are free of the limit.
        disk = (int(said[1]) - RATE) / RATE / len(held)
        if not int(said[2]) or disk < 1 or max(held) > disk / 2:
            raise ValueError(f"a copy held the desktop for {max(held):.2f} s, and the disk for {disk:.1f} s: {said[0]}")
        print(f"PASS: a copy held the desktop for {max(held):.2f} s at most, and the disk for {disk:.1f} s", flush=True)

        def cut(guest):
            enter(guest, "cd apps")
            for copy in "fgh":
                enter(guest, f"cp hello.elf {copy}")

        boot(iso, work, "cut", plain + SLOW, cut, dies=True)

        def check(guest):
            enter(guest, "disk check", "disk_check")

        text = boot(iso, work, "whole", plain, check)
        kept = files(text)
        if image.read_bytes().count(b"\x7fELF") < elf + 4:
            raise ValueError("a synced copy is gone")
        print(f"PASS: the power cut with writes waiting left a whole volume of {kept} files", flush=True)

        rule = work / "fault.conf"
        rule.write_text("".join(f'[inject-error]\nevent = "none"\niotype = "write"\nerrno = "5"\nsector = "{n}"\n' for n in (0, 1)))
        faulty = f"driver=raw,file.driver=blkdebug,file.config={rule},file.image.driver=file,file.image.filename={image}"

        def refused(guest):
            enter(guest, "cd apps")
            start = enter(guest, "cp hello.elf k")
            guest.wait("WOLFOS_DISK_FAILED reason=write_refused", start, 60)
            enter(guest, "disk sync", "disk_sync_failed")
            # What was read is still there, and nothing more is written.
            enter(guest, "ls")

        before = image.read_bytes()[:1024]
        boot(iso, work, "refused", faulty + SLOW, refused, fails=True)
        if image.read_bytes()[:1024] != before:
            raise ValueError("a superblock was written after all")
        if files(boot(iso, work, "after", plain, check)) != kept:
            raise ValueError("the volume changed though its superblock was refused")
        print("PASS: refused after it was promised: said, nothing written after it, and the volume whole", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
