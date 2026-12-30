#!/usr/bin/env python3
"""A Bluetooth keyboard and mouse on a normal boot (ADR-0484): the ISO
everybody starts, with an xHCI controller behind VT-d and
`usbredir_bluetooth_input_device.py` on it.

1. A look around finds both. The keyboard is refused when another passkey is
   typed on it than the screen shows, and paired with the right one, which is
   read off the screen: it is said nowhere else. The mouse needs none.
2. Both are used at once; the keyboard types a command and holds a key, which
   it lets go when it goes out of reach; back, it needs no passkey. The
   adapter is pulled out and put back in, and both come back by themselves.
3. One that is forgotten is let go and not called again.
4. With a passphrase they are kept over a restart (ADR-0549): no key is on the
   disk to be read, nothing is called before the passphrase, and then both come
   back by themselves. A changed file is not used.

This proves nothing about physical devices or radio."""
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import DISK_BYTES, UNIT_DEVICE, Desktop, nvme, require
from qemu_desktop_hibernate_smoke import command as line_of, say
from qemu_desktop_session_smoke import ppm, ready, taskbar_point
from qemu_desktop_usb_smoke import CONTROLLER, check
from usbredir_bluetooth_input_device import CONNECT, Radio
from wolffs_image import Volume

PHRASE = "a grey wolf at 3"
LETTERS = {**{chr(ord("a") + n): 4 + n for n in range(26)}, " ": 0x2C, "\r": 0x28}
DIGITS = "0123456789"
CELL = 6, 10
PROMPT = len("wolf:~$ ")


def crop(rows, x, y, w, h):
    return [row[x:x + w] for row in rows[y:y + h]]


def find(rows, piece):
    """Every place where `piece` is."""
    places = []
    for y in range(len(rows) - len(piece) + 1):
        at = rows[y].find(piece[0])
        while at >= 0:
            if crop(rows, at, y, len(piece[0]), len(piece)) == piece:
                places.append((at, y))
            at = rows[y].find(piece[0], at + 1)
    return places


class Reader:
    """Reads digits off the terminal by how it shows them itself."""

    def __init__(self, desktop: Desktop, root: Path):
        self.desktop, self.path = desktop, root / "screen.ppm"
        r = ready(desktop.text())
        desktop.enter("clear", "WOLFOS_DESKTOP_COMMAND name=clear\r\n")
        desktop.qmp.keys(*DIGITS)
        time.sleep(1)
        rows = self.picture()
        (w, h), at = CELL, r.tx + PROMPT * CELL[0]
        self.shapes = [crop(rows, at + n * w, r.ty, w, h) for n in range(10)]
        desktop.qmp.keys(*["backspace"] * 10)
        if len({tuple(shape) for shape in self.shapes}) != 10:
            raise ValueError("the digits look alike")

    def picture(self):
        """Which pixels are light: the status bar has another background."""
        self.desktop.qmp.execute("screendump", filename=str(self.path))
        width, height, data = ppm(self.path.read_bytes())
        light = bytes(green > 127 for green in data[1::3])
        return [light[at:at + width] for at in range(0, width * height, width)]

    def passkeys(self) -> set[str]:
        """Every six digits side by side on the screen."""
        rows = self.picture()
        there = {place: digit for digit, shape in zip(DIGITS, self.shapes) for place in find(rows, shape)}
        found = set()
        for x, y in there:
            text = "".join(there.get((x + n * CELL[0], y), " ") for n in range(-1, 7))
            if re.fullmatch(r" \d{6} ", text):
                found.add(text.strip())
        return found


class Person:
    """Who sits before the desktop, with a keyboard and a mouse of their own."""

    def __init__(self, desktop: Desktop, radio: Radio):
        self.desktop, self.radio = desktop, radio

    def after(self, act, *lines):
        start = len(self.desktop.output)
        act()
        for line in lines:
            self.desktop.wait(line, start)
            # All of that line: the serial port may be in the middle of it.
            self.desktop.wait("\n", self.desktop.output.find(line.encode(), start))
        return self.desktop.output[start:].decode(errors="replace")

    def ask(self, words):
        self.desktop.enter(words, "WOLFOS_DESKTOP_COMMAND name=bluetooth\r\n")

    def types(self, line):
        for letter in line:
            self.radio.keys(LETTERS[letter])
            self.radio.keys()

    def passkey(self, reader):
        """What the status bar says to type: its letters are the terminal's."""
        for _ in range(20):
            time.sleep(0.5)
            if shown := reader.passkeys():
                if len(shown) != 1:
                    raise ValueError(f"{len(shown)} passkeys are shown")
                return int(shown.pop())
        raise TimeoutError("no passkey was shown")


def session(desktop: Desktop, radio: Radio, root: Path) -> str:
    keyboard, mouse = radio.inputs
    person = Person(desktop, radio)
    after, ask, types = person.after, person.ask, person.types

    def passkey():
        return person.passkey(reader)

    desktop.wait("kind=Bluetooth\r\n")
    desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
    reader = Reader(desktop, root)
    radio.bring(keyboard)
    radio.bring(mouse)
    after(lambda: ask("bluetooth find"), "WOLFOS_BLUETOOTH_LOOKED found=2 inputs=2\r\n")
    # Another passkey than the one that is shown, then that one.
    ask("bluetooth pair 1")
    wrong = passkey()
    after(lambda: radio.type_passkey((wrong + 1) % 10 ** 6), "WOLFOS_BLUETOOTH_FAILED reason=the passkey was not right\r\n")
    if keyboard.bonds or keyboard.on:
        raise ValueError("paired by a wrong passkey")
    # The status bar says that instead, and only then what to type next.
    while reader.passkeys():
        time.sleep(0.2)
    ask("bluetooth pair 1")
    right = passkey()
    after(lambda: radio.type_passkey(right), "WOLFOS_BLUETOOTH_READY link=0 keys=1 pointer=0 proven=1 name=Wolf Keys\r\n")
    after(lambda: ask("bluetooth pair 2"), "WOLFOS_BLUETOOTH_READY link=1 keys=0 pointer=1 proven=0 name=Wolf Mouse\r\n")
    if (keyboard.pairings, mouse.pairings) != (1, 1):
        raise ValueError(f"paired {keyboard.pairings} and {mouse.pairings} times")
    print("PASS: a keyboard was refused with a wrong passkey and paired with the one on the screen; a mouse paired", flush=True)

    after(lambda: types("about\r"), "WOLFOS_DESKTOP_COMMAND name=about\r\n")
    r = ready(desktop.text())
    x, y = r.centre

    def click(to, seen):
        nonlocal x, y
        while (x, y) != to:
            step = [max(-60, min(60, there - here)) for there, here in zip(to, (x, y))]
            radio.move(*step)
            x, y = x + step[0], y + step[1]
        after(lambda: (radio.move(buttons=1), radio.move()), seen)

    click(taskbar_point(r, 1), "WOLFOS_DESKTOP_FOCUS window=3\r\n")
    click(taskbar_point(r, 0), "WOLFOS_DESKTOP_FOCUS window=2\r\n")
    # A key is held when the keyboard goes out of reach: had it stayed held,
    # or gone on repeating, what is typed next would not be a command.
    radio.keys(LETTERS["z"])
    time.sleep(1.5)
    after(lambda: radio.take_away(keyboard), "WOLFOS_BLUETOOTH_GONE link=0\r\n")
    desktop.qmp.keys("ctrl-c")
    after(lambda: radio.bring(keyboard), "WOLFOS_BLUETOOTH_READY link=0 keys=1 pointer=0 proven=1 name=Wolf Keys\r\n")
    after(lambda: types("ls\r"), "WOLFOS_DESKTOP_COMMAND name=ls\r\n")
    print("PASS: it typed a command, held a key, went out of reach and came back without a passkey; the mouse clicked", flush=True)

    after(radio.unplug, "WOLFOS_USB_UNPLUGGED ")
    after(radio.plug, "kind=Bluetooth\r\n", "name=Wolf Keys\r\n", "name=Wolf Mouse\r\n")
    after(lambda: types("about\r"), "WOLFOS_DESKTOP_COMMAND name=about\r\n")
    if (keyboard.pairings, keyboard.reconnections, mouse.pairings, mouse.reconnections) != (1, 2, 1, 1):
        raise ValueError(f"the keyboard paired {keyboard.pairings} times and came back {keyboard.reconnections}, "
                         f"the mouse {mouse.pairings} and {mouse.reconnections}")
    print("PASS: the adapter was pulled out and put back, and both came back by themselves", flush=True)

    after(lambda: ask("bluetooth forget 1"), "WOLFOS_BLUETOOTH_GONE link=")
    calls = len(radio.commands[-1])
    time.sleep(3)
    if keyboard.host is not None or any(opcode == CONNECT for opcode, _ in radio.commands[-1][calls:]):
        raise ValueError("a keyboard that was forgotten was called again")
    # Once more without a command: WolfMonitor's last page looks, and the row
    # below the mouse, which is still known, is the keyboard.
    click(taskbar_point(r, 1), "WOLFOS_DESKTOP_FOCUS window=3\r\n")
    desktop.qmp.keys("left")
    after(lambda: desktop.qmp.keys("ret"), "WOLFOS_BLUETOOTH_LOOKED found=")
    for key in ("down", "down", "ret"):
        time.sleep(0.5)
        desktop.qmp.keys(key)
    again = passkey()
    after(lambda: radio.type_passkey(again), "keys=1 pointer=0 proven=1 name=Wolf Keys\r\n")
    if (keyboard.pairings, mouse.pairings) != (2, 1):
        raise ValueError(f"from the page the keyboard paired {keyboard.pairings} and the mouse {mouse.pairings} times")
    print("PASS: WolfMonitor's page found the keyboard and paired it again", flush=True)
    click(taskbar_point(r, 0), "WOLFOS_DESKTOP_FOCUS window=2\r\n")
    output = desktop.halt()
    # The passkeys are the screen's alone.
    if any(f"{value:06}" in output for value in (wrong, right, again)):
        raise ValueError("a passkey is on the serial port")
    print("PASS: the forgotten keyboard was let go for good", flush=True)
    return output


def paired(desktop: Desktop, radio: Radio, root: Path) -> str:
    """Two devices, known until the restart; then a passphrase."""
    person = Person(desktop, radio)
    desktop.wait("kind=Bluetooth\r\n")
    desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
    reader = Reader(desktop, root)
    for device in radio.inputs:
        radio.bring(device)
    person.after(lambda: person.ask("bluetooth find"), "WOLFOS_BLUETOOTH_LOOKED found=2 inputs=2\r\n")
    person.ask("bluetooth pair 1")
    passkey = person.passkey(reader)
    person.after(lambda: radio.type_passkey(passkey), "name=Wolf Keys\r\n")
    person.after(lambda: person.ask("bluetooth pair 2"), "name=Wolf Mouse\r\n")
    if "WOLFOS_BLUETOOTH_KEPT" in desktop.text():
        raise ValueError("devices were kept without a passphrase")
    desktop.enter("vault set", "WOLFOS_DESKTOP_COMMAND name=vault\r\n")
    line_of(desktop.qmp, PHRASE)
    time.sleep(0.5)
    say(desktop, PHRASE, "set", "kept")
    desktop.wait("WOLFOS_BLUETOOTH_KEPT saved=2 done=1\r\n")
    return desktop.halt()


def locked(desktop: Desktop, radio: Radio) -> Person:
    """The next start, before the passphrase."""
    desktop.wait("kind=Bluetooth\r\n")
    for device in radio.inputs:
        radio.bring(device)
    time.sleep(4)
    if any(device.host is not None for device in radio.inputs) or "WOLFOS_BLUETOOTH_KEPT" in desktop.text():
        raise ValueError("a device was called before the passphrase")
    return Person(desktop, radio)


def back(desktop: Desktop, radio: Radio, _: Path) -> str:
    person = locked(desktop, radio)
    person.after(lambda: say(desktop, PHRASE, "unlock", "open"), "WOLFOS_BLUETOOTH_KEPT opened=2\r\n")
    for name in ("Keys", "Mouse"):
        desktop.wait(f"name=Wolf {name}\r\n")
    person.after(lambda: person.types("about\r"), "WOLFOS_DESKTOP_COMMAND name=about\r\n")
    if [device.pairings for device in radio.inputs] != [0, 0]:
        raise ValueError("a device was paired again")
    person.after(lambda: person.ask("bluetooth forget 2"), "WOLFOS_BLUETOOTH_KEPT saved=1 done=1\r\n")
    return desktop.halt()


def changed(desktop: Desktop, radio: Radio, _: Path) -> str:
    person = locked(desktop, radio)
    person.after(lambda: say(desktop, PHRASE, "unlock", "open"), "WOLFOS_BLUETOOTH_KEPT_ERROR reason=file_damaged\r\n")
    time.sleep(3)
    if any(device.host is not None for device in radio.inputs):
        raise ValueError("a device from a changed file was called")
    return desktop.halt()


def kept(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-radio-") as tmp:
        root = Path(tmp)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        bonds = [{}, {}]
        for part in (paired, back, changed):
            bonds = run(iso, root, part, 1, 0, nvme(disk), bonds)
            image = disk.read_bytes()
            if any(form in image for held in bonds for key in held.values() for form in (key, key[::-1])):
                raise ValueError("a key is on the disk to be read")
            if part is paired:
                print("PASS: with a passphrase both were kept, and no key is on the disk to be read", flush=True)
            elif part is back:
                print("PASS: after a restart nothing was called before the passphrase, and then both came back without pairing", flush=True)
                name = "vault-" + settings_salt(volume) + ".blu"
                data = bytearray(volume.get(name))
                data[40] ^= 1
                volume.put(name, bytes(data))
        print("PASS: a changed file was not used", flush=True)


def settings_salt(volume: Volume) -> str:
    """The salt's first four bytes, as the passphrase's files are named."""
    record = re.search(rb"([0-9a-f]{108})", volume.get("settings.conf"))
    if not record:
        raise ValueError("settings.conf has no passphrase")
    return record[1][12:20].decode()


def run(iso: Path, root: Path, part, plugged: int, unplugged: int, devices=(), bonds=None) -> list[dict]:
    """One start of the machine; what the devices know at its end."""
    channel = root / "usb.sock"
    channel.unlink(missing_ok=True)
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(channel))
        listener.listen(1)
        radio = Radio(listener)
        for device, held in zip(radio.inputs, bonds or ()):
            device.bonds.update(held)
        radio.start()
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, *devices, "-chardev", f"socket,id=channel,path={channel}",
                                      "-device", "usb-redir,chardev=channel,bus=usb.0,port=1,id=radio"])
        try:
            output = part(desktop, radio, root)
        except BaseException:
            print(desktop.text()[-6000:], file=sys.stderr)
            print(f"the controller: {radio.failure!r}", file=sys.stderr)
            raise
        finally:
            desktop.stop()
        if radio.failure:
            raise ValueError(f"the controller refused the guest: {radio.failure!r}")
        require(check(output, ("xhci", "nvme") if devices else ("xhci",), ["Bluetooth"] * plugged, unplugged, 0))
        return [device.bonds for device in radio.inputs]


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-radio-") as tmp:
        run(iso, Path(tmp), session, 2, 1)
    kept(iso)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_bluetooth_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
