#!/usr/bin/env python3
"""USB keyboards, pointers and a disk on a normal boot (ADR-0474): the ISO
everybody starts, with an xHCI controller behind VT-d.

1. A keyboard, a mouse and a blank stick: typed at, a key held, clicked and
   the stick formatted and written; keyboard and mouse are unplugged with a
   key and a button held, PS/2 takes over, and both are plugged in again;
   then a tablet, which types on the keyboard on the screen (ADR-0500);
   then the stick is pulled out and the desktop goes on.
2. The same stick again: its files are there. A keyboard and a tablet behind
   hubs, unplugged with them; a sound device, and devices nothing here can
   use. A mouse and a hub are let go and looked at anew by command, the
   disk of the desktop's files is not (ADR-0479). The machine is powered
   off with everything plugged in.
3. The stick held to 8 writes a second: a program is copied and the desktop
   takes the next command long before the stick has it (ADR-0471).
4. A disk controller too: its disk is the desktop's, not the stick.

The image decides, not only what the kernel says. This proves nothing about
physical devices."""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import ATTACHED, DISK_BYTES, FORBIDDEN, UNIT_DEVICE, Desktop, nvme, require
from qemu_desktop_devices_smoke import CLOSED, leave
from qemu_desktop_session_smoke import TASKBAR_H, button, key, ready, rel, launcher_corner, start_point, taskbar_point

PLUGGED = re.compile(r"^WOLFOS_USB_PLUGGED port=([\d.]+) slot=(\d+) speed=(\w+) id=([0-9a-f]{4}:[0-9a-f]{4}) kind=(\w+)$")
SUMMARY = re.compile(
    r"^WOLFOS_USB_OK plugged=(\d+) unplugged=(\d+) refused=(\d+) reports=(\d+) lost=0 restarts=0 stopped=0$")
CONTROLLER = ["-device", "qemu-xhci,id=usb,p2=8,p3=8"]
USB_BAD = ("WOLFOS_USB_TROUBLE", "WOLFOS_USB_CONTROLLER_FAILED", "WOLFOS_USB_STOPPED")
SMALL_WORLD = 0x7fff
RATE = 8
PULLED = "WOLFOS_DISK_FAILED reason=unplugged"
LEFT = "WOLFOS_DEVICE_LEFT_OUT name=usb_disk reason=unplugged"


def check(output: str, attached: tuple[str, ...], plugged: list[str], unplugged: int, refused: int) -> str | None:
    """The controller was let go last, after exactly these devices."""
    # This machine's SATA controller has no disk.
    output = output.replace("WOLFOS_DEVICE_LEFT_OUT name=ahci reason=no_sata_disk", "")
    for marker in FORBIDDEN + USB_BAD + ("WOLFOS_DEVICE_LEFT_OUT",):
        if marker in output:
            return f"forbidden marker {marker}"
    lines = [line.rstrip("\r") for line in output.splitlines()]
    names = [match[1] for line in lines if (match := ATTACHED.match(line)) and match[1] != "ahci"]
    closed = [match[1] for line in lines if (match := CLOSED.match(line))]
    if names != list(attached) or closed != names[::-1]:
        return f"attached {names}, closed {closed}"
    kinds = [match[5] for line in lines if (match := PLUGGED.match(line))]
    if sorted(kinds) != sorted(plugged):
        return f"plugged {kinds}, want {plugged}"
    ends = [match for line in lines if (match := SUMMARY.match(line))]
    if len(ends) != 1 or tuple(map(int, ends[0].groups()[:3])) != (len(plugged), unplugged, refused):
        return f"summary {[end[0] for end in ends]}"
    return None


def stick(image: Path, slow: str = "") -> list[str]:
    return ["-drive", f"file={image},format=raw,if=none,id=stick,cache=writethrough{slow}",
            "-device", "usb-storage,bus=usb.0,drive=stick,id=stick0"]


def place(r, at: tuple[int, int]) -> list[dict]:
    """The tablet at desktop coordinates `at` of a 1:1 screen."""
    def axis(name, value, size):
        # The middle of the pixel, rounded so that the guest's way back is it.
        return {"type": "abs", "data": {"axis": name, "value": -(-(2 * value + 1) * SMALL_WORLD // (2 * size))}}
    return [axis("x", at[0], r.width), axis("y", at[1], r.height)]


# Of the keyboard on the screen: the row of a key, where in it its middle is
# (quarters of a letter's key, of sixty) and how wide it is.
SCREEN_KEYS = {"e": (1, 16), "m": (3, 35), "back": (0, 56), "ret": (2, 55.5), "hide": (4, 56)}


def screen_key(r, name: str) -> tuple[int, int]:
    row, middle = SCREEN_KEYS[name]
    high = 30 if r.height < 700 else 40
    wide = min(r.width - 8, 960)
    return (r.width - wide) // 2 + int(middle * wide / 60), r.height - TASKBAR_H - 4 - 5 * high + row * high + high // 2


def runs(image: bytes, letter: bytes) -> list[int]:
    return [len(found) - 1 for found in re.findall(rb"(?<!" + letter + rb")" + letter + rb"+\n", image)]


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-") as tmp:
        root = Path(tmp)
        image, disk = root / "stick.img", root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        disk.write_bytes(bytes(DISK_BYTES))

        def boot(body, devices) -> str:
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, *devices])
            try:
                return body(desktop)
            except Exception:
                print(desktop.text()[-8000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        def everything(desktop):
            qmp, r = desktop.qmp, ready(desktop.text())

            def plug(driver, name, kind):
                start = len(desktop.output)
                qmp.execute("device_add", driver=driver, bus="usb.0", id=name)
                desktop.wait(f"kind={kind}\r\n", start)

            def unplug(name):
                start = len(desktop.output)
                qmp.execute("device_del", id=name)
                desktop.wait("WOLFOS_USB_UNPLUGGED ", start)

            def hold(letter, seconds, end):
                """`echo LETTER... > LETTER.txt`, the letter one held key."""
                qmp.keys("e", "c", "h", "o", "spc")
                # QEMU holds each of those for a while, one after another.
                time.sleep(1.2)
                qmp.execute("input-send-event", events=[key(letter, True)])
                time.sleep(seconds)
                end()
                start = len(desktop.output)
                qmp.keys("spc", "shift-dot", "spc", letter, "dot", "t", "x", "t", "ret")
                desktop.wait("WOLFOS_DESKTOP_FILES_CHANGED ", start)

            def click(where, marker, held=lambda: None):
                start = len(desktop.output)
                qmp.send(*where)
                qmp.send(button(True))
                held()
                qmp.send(button(False))
                desktop.wait(marker, start)

            launcher = start_point(r)
            to_launcher = rel(launcher[0] - r.centre[0], launcher[1] - r.centre[1])
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            hold("a", 1.5, lambda: qmp.execute("input-send-event", events=[key("a", False)]))
            click(to_launcher, "WOLFOS_DESKTOP_LAUNCHER state=open")
            click([], "WOLFOS_DESKTOP_LAUNCHER state=closed")
            # Pulled out with a key held: it is let go, and PS/2 is there.
            hold("b", 0.2, lambda: unplug("keyboard"))
            plug("usb-kbd", "keyboard", "keyboard")
            desktop.enter("mkdir typedagain", "WOLFOS_DESKTOP_FILES_CHANGED ")
            click([], "WOLFOS_DESKTOP_LAUNCHER state=open", lambda: unplug("mouse"))
            qmp.keys("esc")
            desktop.wait("WOLFOS_DESKTOP_LAUNCHER state=closed", desktop.output.rindex(b"state=open"))
            plug("usb-tablet", "tablet", "tablet")
            click(place(r, taskbar_point(r, 1)), "WOLFOS_DESKTOP_FOCUS window=3\r\n")
            click(place(r, launcher), "WOLFOS_DESKTOP_LAUNCHER state=open")
            click(place(r, launcher), "WOLFOS_DESKTOP_LAUNCHER state=closed")
            # The keyboard on the screen, with the pointer alone: a letter too
            # much, which Back takes away.
            click(place(r, taskbar_point(r, 0)), "WOLFOS_DESKTOP_FOCUS window=2\r\n")
            desktop.enter("access board on", "WOLFOS_DESKTOP_COMMAND name=access\r\n")
            time.sleep(0.5)

            def tap(*names):
                for name in names:
                    qmp.send(*place(r, screen_key(r, name)))
                    qmp.send(button(True))
                    time.sleep(0.05)
                    qmp.send(button(False))
                    time.sleep(0.05)
            tap("m", "e", "e", "back", "m")
            start = len(desktop.output)
            tap("ret")
            desktop.wait("WOLFOS_DESKTOP_COMMAND name=mem\r\n", start)
            tap("hide")
            desktop.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
            # Over WolfMonitor's entry, one step of the wheel further is WolfSettings.
            click(place(r, launcher), "WOLFOS_DESKTOP_LAUNCHER state=open")
            left, top = launcher_corner(r)
            qmp.send(*place(r, (left + 60, top + 25)))
            for down in (True, False):
                qmp.send({"type": "btn", "data": {"down": down, "button": "wheel-down"}})
            time.sleep(0.5)
            start = len(desktop.output)
            qmp.keys("ret")
            desktop.wait("WOLFOS_DESKTOP_WINDOW app=4 state=open", start)
            unplug("stick0")
            click(place(r, taskbar_point(r, 0)), "WOLFOS_DESKTOP_FOCUS window=2\r\n")
            desktop.enter("mkdir late", PULLED)
            return leave(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF ")

        first = [*stick(image), "-device", "usb-kbd,bus=usb.0,id=keyboard", "-device", "usb-mouse,bus=usb.0,id=mouse"]
        output = boot(everything, first)
        if output.count("WOLFOS_DISK_FAILED ") != 1 or output.count(PULLED) != 1:
            raise ValueError("want the one stick pulled out said once")
        require(check(output.replace(PULLED, "").replace(LEFT, ""), ("xhci",), ["disk", "keyboard", "mouse", "keyboard", "tablet"], 3, 0))
        written = image.read_bytes()
        held, pulled = max(runs(written, b"a"), default=0), max(runs(written, b"b"), default=0)
        if not 10 <= held <= 45 or not 1 <= pulled <= 10 or b"typedagain" not in written:
            raise ValueError(f"a key held gave {held} letters, one pulled out {pulled}")
        print(f"PASS: USB keyboard ({held} letters from a held key), mouse, tablet, the keyboard on the screen and stick, unplugged and plugged in while in use", flush=True)

        def again(desktop):
            # That line's form is for the layout a first start has.
            qmp, r = desktop.qmp, ready(desktop.text().replace(" layout=us ", " layout=tr-q "))
            desktop.enter("rm a.txt", "WOLFOS_DESKTOP_FILES_CHANGED ")
            desktop.qmp.send(*place(r, start_point(r)))
            desktop.qmp.send(button(True))
            desktop.qmp.send(button(False))
            desktop.wait("WOLFOS_DESKTOP_LAUNCHER state=open")
            # The hub with all that is behind it, and then in its place again.
            qmp.execute("device_del", id="hub")
            for port in ("12", "12.1", "12.2", "12.2.1"):
                desktop.wait(f"WOLFOS_USB_UNPLUGGED port={port}\r\n")
            qmp.keys("esc")
            desktop.wait("WOLFOS_DESKTOP_LAUNCHER state=closed")
            start = len(desktop.output)
            qmp.execute("device_add", driver="usb-hub", bus="usb.0", port="4", id="hub")
            desktop.wait("WOLFOS_USB_PLUGGED port=12 ", start)
            qmp.execute("device_add", driver="usb-kbd", bus="usb.0", port="4.8")
            desktop.wait("WOLFOS_USB_NAME port=12.8 name=QEMU USB Keyboard\r\n", start)
            qmp.execute("device_add", driver="usb-mouse", bus="usb.0", port="4.7")
            desktop.wait("WOLFOS_USB_NAME port=12.7 name=QEMU USB Mouse\r\n", start)
            # A mouse is let go and looked at anew, and so is the hub with
            # all behind it, which counts as unplugged. The disk of the desktop's files stays.
            for port, again, back in (("12.7", 0, ()), ("12.7", 1, ("12.7",)), ("12", 1, ("12.7", "12.8"))):
                start = len(desktop.output)
                desktop.enter(f"devices {'reset' if again else 'stop'} usb{port}", f"WOLFOS_USB_LET_GO port=usb{port} again={again}\r\n")
                for port in back:
                    desktop.wait(f"WOLFOS_USB_NAME port={port} ", start)
            stick = re.search(rb"PLUGGED port=(\d+) .* kind=disk", desktop.output)[1].decode()
            desktop.enter(f"devices reset usb{stick}", "WOLFOS_DESKTOP_COMMAND name=devices\r\n")
            if f"WOLFOS_USB_LET_GO port=usb{stick} ".encode() in desktop.output:
                raise ValueError("the disk of the desktop's files was let go")
            desktop.enter("mkdir behindahub", "WOLFOS_DESKTOP_FILES_CHANGED ")
            desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            return leave(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF ")

        strange = ["-device", "usb-ccid,bus=usb.0,port=5", "-audiodev", "none,id=silent",
                   "-device", "usb-audio,bus=usb.0,port=6,audiodev=silent",
                   # One sound device is used; the second is not.
                   "-device", "usb-audio,bus=usb.0,port=7,audiodev=silent"]
        hubs = [word for device in ("usb-hub,id=hub,port=4", "usb-kbd,port=4.1", "usb-hub,port=4.2", "usb-tablet,port=4.2.1")
                for word in ("-device", f"{device},bus=usb.0")]
        output = boot(again, [*stick(image), *strange, *hubs])
        require(check(output, ("xhci",), ["disk", "sound", "hub", "keyboard", "hub", "tablet", "hub", "keyboard", "mouse", "mouse", "hub", "keyboard", "mouse"], 6, 2))
        if output.count("reason=no_driver again=0") != 2 or "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk " not in output or "layout=us " not in output:
            raise ValueError("the volume of the first boot was not mounted beside unknown devices")
        print("PASS: the stick's files are there again; devices without a driver were left alone", flush=True)

        elf, held = image.read_bytes().count(b"\x7fELF"), []

        def slow(desktop):
            desktop.enter("install hello", "WOLFOS_DESKTOP_FILES_CHANGED ")
            desktop.enter("cd apps", "WOLFOS_DESKTOP_COMMAND name=cd\r\n")
            desktop.enter("disk sync", "WOLFOS_DESKTOP_COMMAND name=disk_sync\r\n")
            for copy in "abd":
                desktop.qmp.keys("c", "p", "spc", *"hello", "dot", *"elf", "spc", copy)
                time.sleep(2.5)
                start, entered = len(desktop.output), time.monotonic()
                desktop.qmp.keys("ret")
                desktop.wait("WOLFOS_DESKTOP_COMMAND name=cp\r\n", start)
                held.append(time.monotonic() - entered)
            desktop.enter("disk sync", "WOLFOS_DESKTOP_COMMAND name=disk_sync\r\n")
            if image.read_bytes().count(b"\x7fELF") != elf + 4:
                raise ValueError("a copy is not on the stick after disk sync")
            return leave(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF ")

        output = boot(slow, stick(image, f",throttling.iops-write={RATE}"))
        require(check(output, ("xhci",), ["disk"], 0, 0))
        said = re.search(r"WOLFOS_DISK_QUEUE writes=(\d+) flushes=\d+ promised=(\d+) ", output)
        # Installing is a copy too; the first second's writes are free.
        busy = (int(said[1]) - RATE) / RATE / 4 if said else 0
        if not said or not int(said[2]) or max(held) > busy / 2:
            raise ValueError(f"copies held the desktop for {held} s, and the stick for {busy:.1f} s: {said and said[0]}")
        print(f"PASS: a slow stick held the desktop for {max(held):.2f} s at most, and was busy for {busy:.1f} s a copy", flush=True)

        before = image.read_bytes()

        def other(desktop):
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            return desktop.halt()

        output = boot(other, [*stick(image), *nvme(disk)])
        require(check(output, ("xhci", "nvme"), ["disk"], 0, 0))
        if "WOLFOS_DISK_FOUND bus=nvme " not in output or image.read_bytes() != before or not any(disk.read_bytes()):
            raise ValueError("the machine's own disk was not the one used")
        print("PASS: a machine's own disk comes before a stick, which was not written", flush=True)


def main() -> int:
    if len(sys.argv) < 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_usb_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
