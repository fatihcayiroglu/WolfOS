#!/usr/bin/env python3
"""QEMU acceptance for files that only their person can read (ADR-0534).

The owner of a machine with files chooses a passphrase and has them sealed; the
power goes while that is done. At the next start a wrong passphrase opens
nothing, the right one opens the files, and the work is finished: then neither
the contents nor the names, nor what a program writes meanwhile, are anywhere on
the disk's image. Another passphrase takes the place of the first. At the end
the files are opened for good and every byte is what it was. This proves nothing
about physical devices."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_hibernate_smoke import command as line_of, say
from wolffs_image import Volume

# All of the disk is gone over, which has to last until the power is cut: a fast
# machine was done with 64 MiB before that.
DISK_BYTES = 192 << 20

# Typed with the same keys on a Turkish keyboard, which a new desktop has.
FIRST, SECOND = "a grey wolf at 3", "she boards a boat"
LINE = b"nobody else reads this line of the diary\n"
FILES = {"diary.txt": LINE * 30_000, "letters/to-ada.txt": b"dear ada, " + LINE, "letters/empty.txt": b""}
# What must not be on the image, and what stays there to be read.
HIDDEN = (LINE, b"diary.txt", b"letters", b"to-ada.txt", b"copied.txt", b"now.txt")
READY = "WOLFOS_DESKTOP_READY "


def command(desktop, line: str, name: str) -> None:
    desktop.enter(line, f"WOLFOS_DESKTOP_COMMAND name={name}\r\n")


def choose(desktop, phrase: str) -> None:
    line_of(desktop.qmp, phrase)
    time.sleep(0.5)
    say(desktop, phrase, "set", "kept")


def turned(desktop, opening: bool, start: int = 0) -> None:
    desktop.wait(f"WOLFOS_FILES_TURNED opening={int(opening)} done=1 left=0\r\n", start)


def opened(desktop, phrase: str, kind: str) -> None:
    """The right passphrase has the desktop begin again, with the files."""
    start = len(desktop.output)
    say(desktop, phrase, "unlock", "open")
    desktop.wait(f"WOLFOS_FILES_OPENED kind={kind}\r\n", start)
    desktop.wait(READY, start)
    time.sleep(0.5)


def cut(desktop) -> None:
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    command(desktop, "vault set", "vault")
    choose(desktop, FIRST)
    start = len(desktop.output)
    command(desktop, "vault files on", "vault")
    desktop.wait("WOLFOS_FILES_TURN on=1 begun=1\r\n", start)
    # The key is on the disk soon after. Then the power goes: `stop` kills
    # the emulator.
    time.sleep(0.7)
    if b"WOLFOS_FILES_TURNED" in desktop.output[start:]:
        raise ValueError("it was done before the power could be cut")


def finished(desktop) -> None:
    say(desktop, SECOND, "unlock", "wrong")
    opened(desktop, FIRST, "turning")
    pid = desktop.start("today now.txt", allow=False)
    desktop.ended("today", pid)
    turned(desktop, False)
    command(desktop, "cp diary.txt copied.txt", "cp")
    command(desktop, "disk check", "disk_check")
    desktop.halt()


def changed(desktop) -> None:
    opened(desktop, FIRST, "sealed")
    command(desktop, "vault remove", "vault")
    command(desktop, "vault set", "vault")
    say(desktop, FIRST, "replace", "next")
    line_of(desktop.qmp, SECOND)
    time.sleep(0.5)
    say(desktop, SECOND, "replace", "kept")
    command(desktop, "lock", "lock")
    say(desktop, FIRST, "unlock", "wrong")
    say(desktop, SECOND, "unlock", "open")
    desktop.halt()


def given_back(desktop) -> None:
    say(desktop, FIRST, "unlock", "wrong")
    opened(desktop, SECOND, "sealed")
    command(desktop, "vault files off", "vault")
    turned(desktop, True)
    command(desktop, "vault remove", "vault")
    say(desktop, SECOND, "remove", "removed")
    desktop.halt()


def hidden(disk: Path, when: str) -> None:
    image = disk.read_bytes()
    seen = [text for text in HIDDEN if text in image]
    if seen:
        raise ValueError(f"{when} the disk has {seen}")
    if b"settings.conf" not in image:
        raise ValueError("the image is not what it should be")


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-seal-") as folder:
        root = Path(folder)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        volume.mkdir("letters")
        for path, contents in FILES.items():
            volume.put(path, contents)

        def run(part) -> None:
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk)])
            try:
                part(desktop)
            except BaseException:
                print(desktop.text()[-6000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        run(cut)
        run(finished)
        hidden(disk, "once all is sealed")
        print("PASS: the work went on after the power was cut, and no name and no line is on the disk", flush=True)
        run(changed)
        hidden(disk, "with another passphrase")
        run(given_back)
        for path, contents in {**FILES, "copied.txt": FILES["diary.txt"]}.items():
            if volume.get(path) != contents:
                raise ValueError(f"{path} is not what it was")
        if not volume.get("data/today/now.txt"):
            raise ValueError("what the program saved is gone")
        print("PASS: only the passphrase in use opened the files, and opened for good they are what they were", flush=True)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_seal_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
