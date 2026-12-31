#!/usr/bin/env python3
"""QEMU acceptance for what programs ask of the person (ADR-0536).

A program asks for the network and gets it by a press on the question's
button, or does not by the keyboard. Packages made and signed on this host by
two publishers install only from the one the person trusts; the installed
program asks for the network it was granted, one that was granted none is not
even asked about, and none is once its publisher is trusted no more. The
kernel's reports are read, and the disk's image by its own code on this host.
This proves nothing about physical devices."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
import desktop_look as look
from wolffs_image import Volume
import wolfos_sign
import wolfpkg

DISK_BYTES = 8 << 20
SCREEN = (1280, 800)
# The question's window: 58 by 9 cells with a margin around them, in the
# middle, 8 pixels below the status bar. Its buttons are in the eighth row.
CELL = look.sheet_cell(*SCREEN)
QUESTION = ((SCREEN[0] - 58 * CELL[0]) // 2, look.STATUS_H + 8 + look.MENU_MARGIN)
YES = (QUESTION[0] + 5 * CELL[0], QUESTION[1] + 7 * CELL[1] + CELL[1] // 2)


def key(desktop, *codes: str) -> None:
    desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": code} for code in codes])
    time.sleep(0.2)


def press(desktop, at: tuple[int, int]) -> None:
    """The mouse, by way of the corner it cannot leave."""
    def move(x: int, y: int) -> None:
        desktop.qmp.execute("input-send-event", events=[
            {"type": "rel", "data": {"axis": axis, "value": value}} for axis, value in (("x", x), ("y", y))])
        time.sleep(0.04)
    for _ in range(16):
        move(-100, -100)
    x, y = at
    while x or y:
        step = min(x, 100), min(y, 100)
        move(*step)
        x, y = x - step[0], y - step[1]
    for down in (True, False):
        desktop.qmp.execute("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
        time.sleep(0.1)


def start(desktop, name: str, line: str) -> int:
    begun = len(desktop.output)
    marker = f"WOLFOS_APP_SPAWN name={name} pid="
    desktop.enter(line, marker)
    # The number may come a moment later.
    desktop.wait("\r\n", desktop.output.index(marker.encode(), begun))
    return int(desktop.text()[begun:].split(f"WOLFOS_APP_SPAWN name={name} pid=")[1].split()[0])


def ended(desktop, name: str, pid: int, status: int) -> None:
    desktop.wait(f"WOLFOS_APP_EXIT name={name} pid={pid} exit={status} ")
    desktop.wait("pmm_no_leak=1\r\n", desktop.output.index(f"WOLFOS_APP_EXIT name={name} pid={pid} ".encode()))


def first(desktop) -> None:
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    # The program whose image the packages hold.
    desktop.enter("install ask", "WOLFOS_DESKTOP_COMMAND name=install\r\n")
    pid = start(desktop, "ask", "run ask 10.0.2.2 9 x")
    desktop.wait(f"WOLFOS_ASK pid={pid} program=ask kind=Network name=-\r\n")
    # What is typed is for WolfTerminal, not for the question.
    key(desktop, "ret")
    time.sleep(1.5)
    press(desktop, YES)
    desktop.wait(f"WOLFOS_ANSWER pid={pid} kind=Network yes=1 value=0\r\n")
    # It was let through, to find that there is no network device.
    ended(desktop, "ask", pid, 4)
    pid = start(desktop, "ask", "run ask 10.0.2.2 9 x")
    desktop.wait(f"WOLFOS_ASK pid={pid} program=ask kind=Network name=-\r\n")
    key(desktop, "meta_l", "y")
    key(desktop, "ret")
    desktop.wait(f"WOLFOS_ANSWER pid={pid} kind=Network yes=0 value=-13\r\n")
    ended(desktop, "ask", pid, 3)
    text = desktop.halt()
    if text.count("WOLFOS_ANSWER ") != 2 or text.count("WOLFOS_NET_CONSENT ") != 1:
        raise ValueError("a question was answered by what was not for it")


def second(desktop) -> None:
    def pkg(words: str, marker: str) -> None:
        desktop.enter(f"pkg {words}", marker)

    def asks(name: str) -> int:
        return start(desktop, name, f"run /apps/{name}.elf 10.0.2.2 9 x")

    # The layout is the one it was left with.
    pkg("install graph.wpkg", "WOLFOS_PKG_REFUSED reason=unverified\r\n")
    pkg("trust ada", "WOLFOS_DESKTOP_COMMAND name=pkg\r\n")
    for name, granted in (("graph", 2), ("quiet", 0)):
        pkg(f"install {name}.wpkg", f"WOLFOS_PKG op=install name={name} version=1.2.3 publisher=chosen granted={granted:#x} previous=0x0\r\n")
    # As good a signature, of somebody the person did not choose.
    pkg("install eve.wpkg", "WOLFOS_PKG_REFUSED reason=unverified\r\n")
    pkg("install eve.wpkg --unverified", "WOLFOS_PKG_REFUSED reason=other_publisher\r\n")
    pkg("install changed.wpkg", "WOLFOS_PKG_REFUSED reason=bad_signature\r\n")
    pid = asks("graph")
    desktop.wait(f"WOLFOS_ASK pid={pid} program=graph kind=Network name=-\r\n")
    key(desktop, "meta_l", "y")
    key(desktop, "left")
    key(desktop, "ret")
    desktop.wait(f"WOLFOS_ANSWER pid={pid} kind=Network yes=1 value=0\r\n")
    ended(desktop, "graph", pid, 4)
    pid = asks("quiet")
    desktop.wait(f"WOLFOS_ASK_REFUSED pid={pid} program=quiet kind=Network\r\n")
    ended(desktop, "quiet", pid, 3)
    # What is decided about a built-in program is not for one that took its name.
    pkg("install named.wpkg", "WOLFOS_PKG op=install name=plot version=1.2.3 publisher=chosen granted=0x2 previous=0x0\r\n")
    pid = asks("plot")
    desktop.wait(f"WOLFOS_ASK_REFUSED pid={pid} program=plot kind=Network\r\n")
    ended(desktop, "plot", pid, 3)
    pkg("distrust ada", "WOLFOS_DESKTOP_COMMAND name=pkg\r\n")
    pid = asks("graph")
    desktop.wait(f"WOLFOS_ASK_REFUSED pid={pid} program=graph kind=Network\r\n")
    ended(desktop, "graph", pid, 3)
    text = desktop.halt()
    if text.count("WOLFOS_ASK ") != 1 or f"WOLFOS_APP_CONFINED pid={pid} name=graph " not in text:
        raise ValueError("a program was asked about that may not be allowed anything")


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-questions-") as folder:
        root = Path(folder)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()

        def run(part) -> None:
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk)])
            try:
                part(desktop)
                if "WOLFOS_DESKTOP_ERROR" in desktop.text():
                    raise ValueError("the desktop reported an error")
            except BaseException:
                print(desktop.text()[-6000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        run(first)
        program = volume.get("apps/ask.elf")
        keys = {}
        for who in ("ada", "eve"):
            keys[who] = root / f"{who}.pem"
            wolfos_sign.keygen(keys[who], False)
        volume.put("ada", wolfpkg.publisher(keys["ada"], "ada"))
        volume.put("graph.wpkg", wolfpkg.pack(program, "graph", "1.2.3", ["network"], keys["ada"]))
        volume.put("named.wpkg", wolfpkg.pack(program + b"\0\0", "plot", "1.2.3", ["network"], keys["ada"]))
        volume.put("quiet.wpkg", wolfpkg.pack(program + b"\0", "quiet", "1.2.3", [], keys["ada"]))
        volume.put("eve.wpkg", wolfpkg.pack(program, "graph", "2.0.0", ["network"], keys["eve"]))
        changed = bytearray(wolfpkg.pack(program, "graph", "1.2.4", [], keys["ada"]))
        changed[28] = 15
        volume.put("changed.wpkg", bytes(changed))
        run(second)
        if volume.get("apps/graph.elf") != program or volume.get("apps/publishers.reg"):
            raise ValueError("what is installed, or who is trusted, is not what was told")
        print("PASS: only the person answers what programs ask, and only packages of whom they trust can be allowed", flush=True)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_questions_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, wolfos_sign.SignError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
