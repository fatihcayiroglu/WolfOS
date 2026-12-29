#!/usr/bin/env python3
"""QEMU acceptance for several people on one machine (ADR-0531).

The owner chooses a passphrase, adds bora and signs out while a program runs:
it ends. At the door bora is chosen with a key, has to choose a passphrase, and
then sees and changes nothing but their own files; the disk and the people stay
the owner's. After a restart bora's name is there and the owner's passphrase
does not open it; the owner, chosen with a key, moves bora's folder to the
trash. What each did is read from the disk's image at the end. This proves
nothing about physical devices."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_hibernate_smoke import command as line_of, say
from qemu_desktop_pictures_smoke import DISK_BYTES
from wolffs_image import Volume

# Typed with the same keys on a Turkish keyboard, which a new desktop has.
OWNER, BORA = "a grey wolf at 3", "she boards a boat"
SECRET = b"the owner's alone\n"
READY = "WOLFOS_DESKTOP_READY "


def press(desktop, key: str) -> None:
    desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": key}])


def person(desktop, place: int, start: int) -> None:
    """Somebody's desktop is there, and asks."""
    desktop.wait(f"WOLFOS_DESKTOP_PERSON place={place} of=2\r\n", start)
    desktop.wait(READY, start)
    time.sleep(0.5)


def choose(desktop, phrase: str) -> None:
    line_of(desktop.qmp, phrase)
    time.sleep(0.5)
    say(desktop, phrase, "set", "kept")


def command(desktop, line: str, name: str) -> None:
    desktop.enter(line, f"WOLFOS_DESKTOP_COMMAND name={name}\r\n")


def first(desktop, picture: Path) -> None:
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    command(desktop, "people add bora", "people")
    command(desktop, "vault set", "vault")
    choose(desktop, OWNER)
    command(desktop, "people add bora", "people")
    pid = desktop.start("spin", allow=False)
    start = len(desktop.output)
    command(desktop, "signout", "signout")
    person(desktop, 0, start)
    if f"WOLFOS_APP_EXIT name=spin pid={pid} ".encode() not in desktop.output[start:desktop.output.index(READY.encode(), start)]:
        raise ValueError("a program goes on for the next person")
    start = len(desktop.output)
    press(desktop, "down")
    person(desktop, 1, start)
    desktop.qmp.execute("screendump", filename=str(picture))
    choose(desktop, BORA)
    print("PASS: signing out ended what ran, and the second person chose a passphrase at the door", flush=True)
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    for line, name in (("cp secret.txt stolen", "cp"), ("cp people.conf stolen", "cp"), ("rm people", "rm"), ("mkdir mine", "mkdir"), ("vault remove", "vault")):
        command(desktop, line, name)
    command(desktop, "people add cem", "people_failed")
    pid = desktop.start("today now.txt", allow=False)
    desktop.ended("today", pid)
    command(desktop, "lock", "lock")
    say(desktop, OWNER, "unlock", "wrong")
    # Once somebody is in, nobody else is let in their place.
    start = len(desktop.output)
    press(desktop, "up")
    say(desktop, BORA, "unlock", "open")
    if b"WOLFOS_DESKTOP_PERSON" in desktop.output[start:]:
        raise ValueError("a locked desktop was taken from who is there")
    desktop.halt()


def second(desktop) -> None:
    person(desktop, 1, 0)
    say(desktop, OWNER, "unlock", "wrong")
    start = len(desktop.output)
    press(desktop, "up")
    person(desktop, 0, start)
    say(desktop, OWNER, "unlock", "open")
    command(desktop, "people remove bora", "people")
    command(desktop, "vault remove", "vault")
    say(desktop, OWNER, "remove", "removed")
    start = len(desktop.output)
    command(desktop, "signout", "signout")
    desktop.wait(READY, start)
    time.sleep(0.5)
    if b"WOLFOS_VAULT" in desktop.output[start:] or b"WOLFOS_DESKTOP_PERSON" in desktop.output[start:]:
        raise ValueError("a machine of one person without a passphrase asks for one")
    command(desktop, "disk check", "disk_check")
    desktop.halt()


def absent(volume, path: str) -> bool:
    try:
        volume.get(path)
    except ValueError:
        return True
    return False


def proof(iso: Path, picture: Path | None) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-people-") as folder:
        root = Path(folder)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        volume.put("secret.txt", SECRET)

        def run(part) -> None:
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk)])
            try:
                part(desktop)
            except BaseException:
                print(desktop.text()[-6000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        run(lambda desktop: first(desktop, picture or root / "door.ppm"))
        if not volume.get("people/bora/data/today/now.txt"):
            raise ValueError("bora's program saved nothing")
        for path in ("people/bora/stolen", "stolen", "data/today/now.txt", "people/cem"):
            if not absent(volume, path):
                raise ValueError(f"{path} is there")
        if b"last=bora\n" not in volume.get("people.conf") or volume.get("secret.txt") != SECRET:
            raise ValueError("the owner's files are not what they were")
        print("PASS: the second person had their own files and nothing of the owner's", flush=True)
        run(second)
        if not volume.get(".trash/bora/data/today/now.txt") or volume.get("secret.txt") != SECRET:
            raise ValueError("bora's files are not in the trash")
        print("PASS: after a restart each passphrase opened its own desktop alone, and who was removed is in the trash", flush=True)


def main() -> int:
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_people_smoke.py ISO [SCREENSHOT]")
        return 2
    try:
        proof(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) > 2 else None)
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
