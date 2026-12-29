#!/usr/bin/env python3
"""A USB camera on a normal boot (ADR-0486): the ISO everybody starts, with an
xHCI controller behind VT-d and `usbredir_camera_device.py` on it.

1. A program that was not allowed to does not switch it on. Allowed, it shows
   whole pictures, pixel for pixel, and none of those that came broken; the
   status bar says who sees; another program does not get the camera.
2. A picture that is kept and what the camera's microphone hears meanwhile are
   on the disk. Taking the consent back switches the camera off.
3. The larger pictures come more slowly, as only then they fit. Pulled out
   meanwhile, the camera ends its program and works when it is back.

This proves nothing about physical cameras."""
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import DISK_BYTES, UNIT_DEVICE, Desktop, nvme, require
from qemu_desktop_session_smoke import ppm, wait_for
from qemu_desktop_usb_smoke import CONTROLLER, check
from usbredir_camera_device import MICROPHONE, Webcam, picture, rgb

BMP = 54 + 320 * 240 * 3
WAV = 4044
TERMINAL, PROGRAM = 2, 9


def shown(screen: bytes, size: tuple[int, int], known: dict[int, bytes]) -> int | None:
    """Which of the camera's pictures is whole on the screen; None if none is.
    A picture of which only the top row is there is an error."""
    width, height, pixels = ppm(screen)
    row = size[0] * 3
    for number, image in known.items():
        at = pixels.find(image[:row])
        while at >= 0 and at % 3:
            at = pixels.find(image[:row], at + 1)
        if at < 0:
            continue
        for y in range(size[1]):
            line = pixels[at + y * width * 3:][:row]
            if line != image[y * row:][:row]:
                raise ValueError(f"picture {number} is not whole on the screen: row {y}")
        return number
    return None


def settled(capture, size: tuple[int, int], known: dict[int, bytes]) -> int | None:
    """What `shown` finds. QEMU captures without waiting for the guest, so a
    capture may fall into a picture being painted: such a one has changed in
    the next. One that stays as it was, or comes again and again, is an error."""
    before = ""
    for _ in range(5):
        try:
            return shown(capture(), size, known)
        except ValueError as torn:
            if str(torn) == before:
                raise
            before = str(torn)
        time.sleep(0.05)
    raise ValueError(before)


def bottom_row(image: bytes, width: int) -> bytes:
    """What a BMP begins with after its header."""
    row = image[-width * 3:]
    return b"".join(row[at:at + 3][::-1] for at in range(0, len(row), 3))


def proof(iso: Path) -> None:
    small = {number: rgb(picture(320, 240, number)) for number in range(16) if number % 4 != 3}
    broken = {number: rgb(picture(320, 240, number)) for number in (19,)}
    with tempfile.TemporaryDirectory(prefix="wolfos-cam-") as tmp, socket.socket(socket.AF_UNIX) as listener:
        root = Path(tmp)
        channel = root / "usb.sock"
        listener.bind(str(channel))
        listener.listen(1)
        image = root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        camera = Webcam(listener)
        camera.start()
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, *nvme(image), "-chardev", f"socket,id=channel,path={channel}",
                                      "-device", "usb-redir,chardev=channel,bus=usb.0,port=1,id=camera"])

        def screen():
            path = root / "screen.ppm"
            desktop.qmp.execute("screendump", filename=str(path))
            return path.read_bytes()

        def seen(count):
            """Different whole pictures, as they come."""
            numbers = []
            until = time.monotonic() + 60
            while len(numbers) < count:
                if time.monotonic() > until:
                    raise TimeoutError(f"only {numbers} were shown")
                if settled(screen, (320, 240), broken) is not None:
                    raise ValueError("a broken picture was shown")
                number = settled(screen, (320, 240), small)
                if number is not None and number not in numbers:
                    numbers.append(number)
            return numbers

        def focus(window):
            """Give a window the keyboard, by Alt-Tab."""
            for _ in range(10):
                start = len(desktop.output)
                desktop.qmp.keys("alt-tab")
                # A window that opened meanwhile is told of at the next key.
                desktop.wait("WOLFOS_DESKTOP_FOCUS window=", start)
                try:
                    wait_for(desktop.proc, desktop.output, f"WOLFOS_DESKTOP_FOCUS window={window}\r\n".encode(), time.monotonic() + 1, start=start)
                    return
                except TimeoutError:
                    pass
            raise ValueError(f"window {window} did not get the keyboard")

        try:
            desktop.wait("kind=camera\r\n")
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            first = desktop.start("camera", allow=False)
            time.sleep(1)
            if camera.streaming or camera.committed:
                raise ValueError("the camera was switched on without consent")
            desktop.enter(f"camera allow {first}", f"WOLFOS_CAMERA pid={first} allowed=1\r\n")
            desktop.wait("WOLFOS_USB_CAMERA size=320x240 ")
            numbers = seen(4)
            if camera.committed != [((320, 240), 33)]:
                raise ValueError(f"the guest settled on {camera.committed}")
            print(f"PASS: allowed, a program showed whole pictures of a camera, {numbers} among them, and no broken one", flush=True)

            focus(TERMINAL)
            second = desktop.start("camera", allow=False)
            desktop.enter(f"camera allow {second}", f"WOLFOS_CAMERA pid={second} allowed=1\r\n")
            desktop.wait(f"WOLFOS_APP_EXIT name=camera pid={second} exit=1 ")
            listening = desktop.start("record 500", allow=False)
            desktop.enter(f"mic allow {listening}", f"WOLFOS_AUDIO_MIC pid={listening} allowed=1\r\n")
            desktop.wait(f"WOLFOS_APP_SAVED pid={listening} path=data/record/last.wav bytes={WAV}\r\n")
            # 7: some of it was lost, as a busy host may not keep up with both;
            # `make desktop-usb-sound-smoke` proves every sample.
            ended = f"WOLFOS_APP_EXIT name=record pid={listening} exit="
            desktop.wait(ended)
            # The number comes after what was waited for: have the whole line.
            desktop.wait("\r\n", bytes(desktop.output).index(ended.encode()))
            if not re.search(rf"name=record pid={listening} exit=[07] ", desktop.text()):
                raise ValueError("the microphone was not heard")
            focus(PROGRAM)
            desktop.qmp.keys("s")
            desktop.wait(f"WOLFOS_APP_SAVED pid={first} path=data/camera/1.bmp bytes={BMP}\r\n")
            seen(2)
            focus(TERMINAL)
            desktop.enter(f"camera deny {first}", f"WOLFOS_CAMERA pid={first} allowed=0\r\n")
            desktop.ended("camera", first)
            if camera.streaming or camera.alternates[1]:
                raise ValueError("the camera is on without consent")
            whole = int(re.findall(r"WOLFOS_USB_CAMERA_OFF pictures=(\d+)", desktop.text())[-1])
            print(f"PASS: it was the only one to see, kept a picture while the camera's microphone was heard, and saw {whole} pictures until the consent was taken back", flush=True)

            large = desktop.start("camera 800x600", allow=False)
            desktop.enter(f"camera allow {large}", f"WOLFOS_CAMERA pid={large} allowed=1\r\n")
            desktop.wait("WOLFOS_USB_CAMERA size=640x480 ")
            time.sleep(2)
            if camera.committed[-1] != ((640, 480), 100):
                raise ValueError(f"the guest settled on {camera.committed}")
            camera.unplug()
            desktop.wait(f"WOLFOS_APP_EXIT name=camera pid={large} exit=4 ")
            start = len(desktop.output)
            camera.plug()
            desktop.wait("kind=camera\r\n", start)
            last = desktop.start("camera", allow=False)
            desktop.enter(f"camera allow {last}", f"WOLFOS_CAMERA pid={last} allowed=1\r\n")
            seen(2)
            desktop.qmp.keys("q")
            desktop.ended("camera", last)
            print("PASS: larger pictures came more slowly; the camera was pulled out meanwhile and worked when it was back", flush=True)
            text = desktop.halt()
        except BaseException:
            print(desktop.text()[-6000:], file=sys.stderr)
            print(f"the camera: {camera.failure!r}, {camera.committed}", file=sys.stderr)
            raise
        finally:
            desktop.stop()
        if camera.failure:
            raise ValueError(f"the camera refused the guest: {camera.failure!r}")
        require(check(text, ("xhci", "nvme"), ["camera"] * 2, 1, 0))
        disk = image.read_bytes()
        header = b"BM" + struct.pack("<I", BMP)
        if not any(bottom_row(whole, 320)[:512 - 54] in disk for whole in small.values()) or header not in disk:
            raise ValueError("the picture that was kept is not on the disk")
        stereo = b"".join(MICROPHONE[at:at + 2] * 2 for at in range(0, len(MICROPHONE), 2))
        if stereo * 4 not in disk:
            raise ValueError("what the microphone heard is not on the disk")


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_camera_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
