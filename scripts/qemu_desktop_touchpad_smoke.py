#!/usr/bin/env python3
"""A touchpad's fingers on a normal boot (ADR-0477): the ISO everybody starts,
with an xHCI controller behind VT-d and `usbredir_touchpad_device.py` on it.

1. The pad is made to tell of fingers. Taps, a tap and a drag, a press of the
   pad, two fingers that scroll and pinch, and three that swipe do what they
   mean; a pad pulled out while it was pressed lets go of what it held.
2. A pad that refuses to be more than a mouse is one.
3. A touch screen (ADR-0485): a tap clicks where it is, a finger that is held
   does not click left, one that moves drags a window by its title, also when
   the screen is pulled out meanwhile, and two scroll what is under them.

This proves nothing about physical devices, nor about pads that are not on
USB."""
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, require
from qemu_desktop_session_smoke import key, ppm, ready, taskbar_point
from qemu_desktop_usb_smoke import CONTROLLER, check
from usbredir_touchpad_device import MODE, Pad, Screen

MOVED = re.compile(r"WOLFOS_DESKTOP_MOVED window=7 x=(\d+) y=(\d+)\r\n")
THREE = [(300, 300), (500, 300), (700, 300)]
# A touch this soon after a key is a palm's.
TYPED = 0.5


def differ(one: bytes, other: bytes) -> float:
    """Which part of two pictures' pixels is not the same."""
    (width, height, a), (*size, b) = ppm(one), ppm(other)
    if [width, height] != size:
        raise ValueError("pictures of different sizes")
    return sum(a[i:i + 3] != b[i:i + 3] for i in range(0, len(a), 3)) / (width * height)


def moves(text: str) -> list[tuple[int, int]]:
    return [(int(match[1]), int(match[2])) for match in MOVED.finditer(text)]


def fingers(desktop: Desktop, pad: Pad, root: Path) -> str:
    def after(act, *lines):
        start = len(desktop.output)
        act()
        for line in lines:
            desktop.wait(line, start)
            # All of that line: the serial port may be in the middle of it.
            desktop.wait("\n", desktop.output.find(line.encode(), start))
        return desktop.output[start:].decode(errors="replace")

    def picture():
        path = root / "screen.ppm"
        desktop.qmp.execute("screendump", filename=str(path))
        return path.read_bytes()

    def held(name, down):
        desktop.qmp.execute("input-send-event", events=[key(name, down)])

    desktop.wait("kind=touchpad\r\n")
    if pad.modes != [bytes([MODE, 3, 3])]:
        raise ValueError(f"the pad was told {pad.modes}")
    desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
    time.sleep(TYPED)
    # The terminal is under the pointer: another window, and back by a tap.
    after(lambda: pad.stroke(THREE, (-8, 0)), "WOLFOS_DESKTOP_FOCUS window=3\r\n")
    after(lambda: pad.stroke(THREE, (8, 0)), "WOLFOS_DESKTOP_FOCUS window=2\r\n")
    after(lambda: pad.stroke(THREE, (-8, 0)), "WOLFOS_DESKTOP_FOCUS window=3\r\n")
    after(pad.tap, "WOLFOS_DESKTOP_FOCUS window=2\r\n")
    for state in ("open", "closed"):
        after(lambda: pad.stroke([(x, 500) for x, _ in THREE], (0, -8)), f"WOLFOS_DESKTOP_LAUNCHER state={state}\r\n")
    after(lambda: pad.stroke([(x, 200) for x, _ in THREE], (0, 8)), "WOLFOS_DESKTOP_WINDOW app=2 state=minimized\r\n")
    print("PASS: three fingers changed windows, opened the launcher and put a window away; one tapped", flush=True)

    # WolfFiles, as large as the screen: its last entry is this file.
    after(lambda: desktop.qmp.keys("meta_l-4"), "WOLFOS_DESKTOP_WINDOW app=7 state=open\r\n")
    after(lambda: desktop.qmp.keys("meta_l-up"), "WOLFOS_DESKTOP_MOVED window=7 ")
    time.sleep(TYPED)
    pad.stroke([(400, 500), (600, 500)], (0, -10))
    time.sleep(0.3)
    after(lambda: desktop.qmp.keys("ret"), "WOLFOS_DESKTOP_FILE_OPENED path=settings.conf ")
    time.sleep(TYPED)
    before = picture()
    for step in range(40):
        pad.frame([(400 - 6 * step, 300), (600 + 6 * step, 300)])
    pad.lift()
    time.sleep(1)
    near = differ(before, picture())
    for step in range(40):
        pad.frame([(160 + 6 * step, 300), (840 - 6 * step, 300)])
    pad.lift()
    time.sleep(1)
    far = differ(before, picture())
    # The clock and the files' generation may have changed.
    if near < 0.01 or far > 0.005 or far * 4 > near:
        raise ValueError(f"a pinch changed {near:.2%} of the screen, back again {far:.2%}")
    print(f"PASS: two fingers scrolled a list to its end, and magnified ({near:.1%} of the screen changed) and back", flush=True)

    # With the GUI key held a window is moved from anywhere in it.
    held("meta_l", True)
    pad.tap()
    pad.go([(300, 300)], (4, 0), 20)
    dragged = moves(after(pad.lift, "WOLFOS_DESKTOP_MOVED window=7 "))
    pad.go([(300, 200)], (0, 4), 20, pressed=True)
    pressed = moves(after(pad.unplug, "WOLFOS_USB_UNPLUGGED ", "WOLFOS_DESKTOP_MOVED window=7 "))
    held("meta_l", False)
    (x, y), (at, low) = dragged[-1], pressed[-1]
    if x < 40 or at != x or low < y + 20:
        raise ValueError(f"dragged to {dragged} and {pressed}")
    # Nothing is held any more: moving moves the pointer alone.
    after(pad.plug, "kind=touchpad\r\n")
    start = len(desktop.output)
    pad.stroke([(300, 300)], (4, 4), 20)
    after(lambda: pad.stroke([(x, 500) for x, _ in THREE], (0, -8)), "WOLFOS_DESKTOP_LAUNCHER state=open\r\n")
    if moves(desktop.output[start:].decode(errors="replace")):
        raise ValueError("a pad that was pulled out still holds its button")
    desktop.qmp.keys("esc")
    desktop.wait("WOLFOS_DESKTOP_LAUNCHER state=closed", start)
    after(lambda: desktop.qmp.keys("meta_l-1"), "WOLFOS_DESKTOP_FOCUS window=2\r\n")
    time.sleep(TYPED)  # until QEMU let those keys go
    # That "halt" works says that no swipe left a key held in the terminal.
    print(f"PASS: a tap and a drag, and a pressed pad, moved a window by {x} and {low - y}; unplugged, it let go", flush=True)
    return desktop.halt()


def mouse(desktop: Desktop, pad: Pad, _: Path) -> str:
    """The taskbar begins at the lower left with WolfTerminal and WolfMonitor."""
    desktop.wait("kind=mouse\r\n")
    if len(pad.modes) != 1:
        raise ValueError(f"the pad was told {pad.modes}")
    r = ready(desktop.text())
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    x, y = r.centre
    # Into the lower left corner, and a little back.
    for _ in range(max(x, y) // 100 + 2):
        pad.move(-100, 100)
    to = taskbar_point(r, 1)
    pad.move(to[0] // 2, to[1] - r.height + 1)
    pad.move(to[0] - to[0] // 2, 0)
    start = len(desktop.output)
    pad.move(0, 0, 1)
    pad.move(0, 0, 0)
    desktop.wait("WOLFOS_DESKTOP_FOCUS window=3\r\n", start)
    desktop.qmp.keys("meta_l-1")
    desktop.wait("WOLFOS_DESKTOP_FOCUS window=2\r\n", start)
    time.sleep(TYPED)
    print("PASS: a pad that refused stayed a mouse, and moved and clicked", flush=True)
    return desktop.halt()


def glass(desktop: Desktop, screen: Screen, root: Path) -> str:
    desktop.wait("kind=touchscreen\r\n")
    if screen.modes != [bytes([MODE, 2, 3])]:
        raise ValueError(f"the screen was told {screen.modes}")
    r = ready(desktop.text())
    desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")

    def at(x, y):
        return screen.place(x, y, r.width, r.height)

    def seen(line, start):
        desktop.wait(line, start)
        desktop.wait("\n", desktop.output.find(line.encode(), start))

    def tap(x, y, frames=4):
        start = len(desktop.output)
        for _ in range(frames):
            screen.frame([at(x, y)])
        screen.lift()
        return start

    def picture():
        path = root / "screen.ppm"
        desktop.qmp.execute("screendump", filename=str(path))
        return path.read_bytes()

    seen("WOLFOS_DESKTOP_FOCUS window=3\r\n", tap(*taskbar_point(r, 1)))
    seen("WOLFOS_DESKTOP_FOCUS window=2\r\n", tap(*taskbar_point(r, 0)))
    # Held, it is no left click; the next tap is one again.
    held = tap(*taskbar_point(r, 1), 200)
    time.sleep(0.5)
    if b"WOLFOS_DESKTOP_FOCUS" in desktop.output[held:]:
        raise ValueError("a finger that was held clicked left")
    # WolfFiles, dragged by its title, which is above the corner it tells, and then until the screen is pulled out.
    seen("WOLFOS_DESKTOP_WINDOW app=7 state=open\r\n", tap(*taskbar_point(r, 3)))
    start = len(desktop.output)
    desktop.qmp.keys("meta_l-alt-down")
    seen("WOLFOS_DESKTOP_MOVED window=7 ", start)
    x, y = moves(desktop.output[start:].decode(errors="replace"))[-1]
    for left_by in (screen.lift, screen.unplug):
        start = len(desktop.output)
        # What the system had not fetched when the screen is pulled out is lost
        # with it: the finger rests where it is to end.
        for step in [*range(21), *[20] * 20]:
            screen.frame([at(x + 60 + 5 * step, y - 8 - 2 * step)])
        left_by()
        end = f"WOLFOS_DESKTOP_MOVED window=7 x={x + 100} y={y - 40}\r\n"
        seen(end, start)
        x, y = x + 100, y - 40
    seen("WOLFOS_USB_UNPLUGGED ", start)
    start = len(desktop.output)
    screen.plug()
    seen("kind=touchscreen\r\n", start)
    # Let go of, it stays: a drag beside it moves nothing.
    start = len(desktop.output)
    for step in range(10):
        screen.frame([at(20 + 5 * step, r.height // 2)])
    screen.lift()
    seen("WOLFOS_DESKTOP_FOCUS window=2\r\n", tap(*taskbar_point(r, 0)))
    if moves(desktop.output[start:].decode(errors="replace")):
        raise ValueError("a screen that was pulled out still drags")
    print(f"PASS: a touch screen tapped, held and dragged a window to {x},{y}, also as it was pulled out", flush=True)

    # Two fingers over WolfFiles at the top of its list.
    seen("WOLFOS_DESKTOP_FOCUS window=7\r\n", tap(*taskbar_point(r, 3)))
    time.sleep(TYPED)
    before = picture()
    for step in range(30):
        screen.frame([at(x + 60, y + 140 - 4 * step), at(x + 160, y + 140 - 4 * step)])
    screen.lift()
    time.sleep(1)
    if differ(before, picture()) < 0.002:
        raise ValueError("two fingers did not scroll")
    seen("WOLFOS_DESKTOP_FOCUS window=2\r\n", tap(*taskbar_point(r, 0)))
    print("PASS: two fingers on it scrolled what is under them", flush=True)
    return desktop.halt()


def proof(iso: Path) -> None:
    for body, kind, refuses, plugged, unplugged in ((fingers, Pad, False, ["touchpad"] * 2, 1), (mouse, Pad, True, ["mouse"], 0),
                                                    (glass, Screen, False, ["touchscreen"] * 2, 1)):
        with tempfile.TemporaryDirectory(prefix="wolfos-pad-") as tmp, socket.socket(socket.AF_UNIX) as listener:
            root = Path(tmp)
            channel = root / "usb.sock"
            listener.bind(str(channel))
            listener.listen(1)
            pad = kind(listener, refuses)
            pad.start()
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, "-chardev", f"socket,id=channel,path={channel}",
                                          "-device", "usb-redir,chardev=channel,bus=usb.0,port=1,id=pad"])
            try:
                output = body(desktop, pad, root)
            except BaseException:
                print(desktop.text()[-6000:], file=sys.stderr)
                print(f"the pad: {pad.failure!r}", file=sys.stderr)
                raise
            finally:
                desktop.stop()
            if pad.failure:
                raise ValueError(f"the pad refused the guest: {pad.failure!r}")
            require(check(output, ("xhci",), plugged, unplugged, 0))


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_touchpad_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
