#!/usr/bin/env python3
"""WolfDisplay's second head on QEMU's VirtIO-GPU (ADR-0390).

QEMU gets one virtio-vga with two outputs. With no display backend QEMU
keeps output 1 disabled, so this script serves output 1 over VNC on the
loopback address and, as a VNC client, asks for a 1024x768 desktop on it
(RFB SetDesktopSize) before the guest runs. QEMU then reports the second
head enabled at that size and builds its EDID.

The kernel must find both scanouts in the device's configuration and in
GET_DISPLAY_INFO, read the second scanout's EDID as the queue's third
completion, and lay both outputs out with WolfDisplay. This script checks
every number against what it asked QEMU for. Nothing is drawn on the
second head; the kernel sets no mode.
"""
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time

from qemu_virtio_gpu_edid_live_smoke import (EDID, MONITOR_ID, MONITOR_NAME, TEST_OK,
                                            validate_scale_preview)
from qemu_virtio_gpu_pci_smoke import DISPLAY_INFO, validate as validate_gpu

SECOND = (1024, 768)
# The pointer moves 5 pixels right from scanout 0's last column, 10 down.
POINTER_STEP = 5
POINTER_Y = 10

EDID_DUAL = re.compile(EDID.pattern.replace("notify_writes=2", "notify_writes=3"))
assert EDID_DUAL.pattern != EDID.pattern
SCANOUTS = "WOLFOS_VIRTIO_GPU_SCANOUTS_OK enabled=2 total=16"
HEAD = re.compile(
    r"WOLFOS_WOLFDISPLAY_HEAD scanout=1 device_scanouts=([0-9]+) enabled=([01]) "
    r"width=([0-9]+) height=([0-9]+) edid_size=([0-9]+) modes=([0-9]+) "
    r"preferred_width=([0-9]+) preferred_height=([0-9]+) refresh_millihz=([0-9]+) "
    r"manufacturer=([A-Za-z]+) product=([0-9a-f]{4}) used_idx=3 used_len=1056 mode_writes=0"
)
LAYOUT = re.compile(
    r"WOLFOS_WOLFDISPLAY_LAYOUT outputs=2 primary=([0-9]+) "
    r"extended0=(-?[0-9]+),(-?[0-9]+),([0-9]+)x([0-9]+) "
    r"extended1=(-?[0-9]+),(-?[0-9]+),([0-9]+)x([0-9]+) "
    r"extended_bounds=([0-9]+)x([0-9]+) mirrored_bounds=([0-9]+)x([0-9]+) "
    r"pointer_to=([0-9]+):([0-9]+),([0-9]+) drawn=0"
)


def one(lines, prefix, pattern):
    found = [(i, pattern.fullmatch(line)) for i, line in enumerate(lines) if line.startswith(prefix)]
    if len(found) != 1 or found[0][1] is None:
        return None, None
    return found[0]


def check_dual(output: str) -> str | None:
    """None when the two heads and their layout are what QEMU was given."""
    lines = output.splitlines()
    if any("WOLFOS_WOLFDISPLAY_DUAL_HEAD_FAIL" in line or "EDID_LIVE_FAIL" in line for line in lines):
        return "the kernel reported a failure"
    if lines.count(SCANOUTS) != 1:
        return "GET_DISPLAY_INFO did not show exactly two enabled scanouts"
    di, display = one(lines, "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK ", DISPLAY_INFO)
    ei, edid = one(lines, "WOLFOS_VIRTIO_GPU_EDID_LIVE_OK ", EDID_DUAL)
    hi, head = one(lines, "WOLFOS_WOLFDISPLAY_HEAD ", HEAD)
    li, layout = one(lines, "WOLFOS_WOLFDISPLAY_LAYOUT ", LAYOUT)
    if display is None or edid is None or head is None or layout is None:
        return "a display, EDID, head or layout line is missing or malformed"
    if lines.count(TEST_OK) != 1 or not di < ei < hi < li < lines.index(TEST_OK):
        return "the lines are out of order"
    enabled, w0, h0 = map(int, display.groups())
    if enabled != 1 or (int(edid.group(3)), int(edid.group(4))) != (w0, h0):
        return "scanout 0 is not enabled at its EDID's preferred size"
    scanouts, on, w1, h1, size, modes, pw, ph, mhz = map(int, head.groups()[:9])
    if scanouts != 2 or on != 1:
        return f"the device reports {scanouts} scanouts, scanout 1 enabled={on}"
    if (w1, h1) != SECOND or (pw, ph) != SECOND:
        return f"scanout 1 is {w1}x{h1}, preferring {pw}x{ph}; QEMU was asked for {SECOND[0]}x{SECOND[1]}"
    if size < 128 or size > 1024 or size % 128 or not 1 <= modes <= 16 or not 1000 <= mhz <= 1_000_000:
        return "scanout 1's EDID is out of range"
    if (head.group(10), head.group(11)) != ("RHT", "1234"):
        return "scanout 1's EDID is not QEMU's monitor"
    got = tuple(map(int, layout.groups()))
    want = (0, 0, 0, w0, h0, w0, 0, w1, h1, w0 + w1, max(h0, h1), min(w0, w1), min(h0, h1),
            1, POINTER_STEP - 1, POINTER_Y)
    if got != want:
        return f"the layout is {got}, not {want}"
    return None


def rfb_set_desktop_size(port: int, width: int, height: int) -> socket.socket:
    """A VNC client asking QEMU for a width x height desktop on its head."""
    sock = socket.create_connection(("127.0.0.1", port), timeout=10)

    def take(count):
        data = b""
        while len(data) < count:
            part = sock.recv(count - len(data))
            if not part:
                raise ConnectionError("VNC server closed")
            data += part
        return data

    if not take(12).startswith(b"RFB 003."):
        raise ConnectionError("not an RFB server")
    sock.sendall(b"RFB 003.008\n")
    types = take(take(1)[0])
    if 1 not in types:
        raise ConnectionError("VNC server wants authentication")
    sock.sendall(b"\x01")
    if take(4) != b"\0\0\0\0":
        raise ConnectionError("VNC security handshake refused")
    sock.sendall(b"\x01")
    init = take(24)
    take(struct.unpack(">I", init[20:24])[0])
    # ExtendedDesktopSize (-308) tells QEMU this client can resize.
    encodings = [-308, -223, 0]
    sock.sendall(struct.pack(">BxH", 2, len(encodings)) + b"".join(struct.pack(">i", e) for e in encodings))
    sock.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, 16, 16))
    time.sleep(0.5)
    screen = struct.pack(">IHHHHI", 0, 0, 0, width, height, 0)
    sock.sendall(struct.pack(">BxHHBx", 251, width, height, 1) + screen)
    return sock


def free_display() -> int:
    for display in range(20, 80):
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", 5900 + display)) != 0:
                return display
    raise RuntimeError("no free VNC display")


def qmp(path: Path, command: str) -> None:
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(10)
        sock.connect(str(path))
        reader = sock.makefile("rb")
        reader.readline()
        for name in ("qmp_capabilities", command):
            sock.sendall(('{"execute": "%s"}\n' % name).encode())
            while b'"return"' not in (line := reader.readline()):
                if not line or b'"error"' in line:
                    raise ConnectionError(f"QMP {name}: {line!r}")


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_wolfdisplay_dual_head_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-dual-head-") as work:
        serial = Path(work) / "serial.log"
        control = Path(work) / "qmp.sock"
        display = free_display()
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
            "-vga", "none", "-device", "virtio-vga,max_outputs=2,id=gpu",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-vnc", f"127.0.0.1:{display},display=gpu,head=1",
            "-qmp", f"unix:{control},server=on,wait=off", "-S",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        qemu = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        client = None
        try:
            for _ in range(100):
                if control.exists():
                    break
                time.sleep(0.1)
            client = rfb_set_desktop_size(5900 + display, *SECOND)
            time.sleep(1)
            qmp(control, "cont")
            code = qemu.wait(timeout=90)
        except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
            qemu.kill()
            qemu.wait()
            print(f"FAIL: dual-head QEMU run: {error}")
            print(serial.read_text(errors="replace") if serial.exists() else "")
            return 1
        finally:
            if client is not None:
                client.close()
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        if not validate_gpu(output, code, require_display_info=True):
            print("FAIL: the VirtIO-GPU and GET_DISPLAY_INFO proof is missing")
            return 1
        if not validate_scale_preview(output, notify_writes=3):
            print("FAIL: scanout 0's display-scale preview is missing or inconsistent")
            return 1
        monitors = [line for line in output.splitlines()
                    if line.startswith(("WOLFOS_VIRTIO_GPU_MONITOR_ID ", "WOLFOS_VIRTIO_GPU_MONITOR_NAME "))]
        if monitors != [MONITOR_ID, MONITOR_NAME]:
            print("FAIL: scanout 0's QEMU monitor identification is missing")
            return 1
        problem = check_dual(output)
        if problem:
            print(f"FAIL: {problem}")
            return 1
        print(f"PASS: WolfDisplay found QEMU's second head at {SECOND[0]}x{SECOND[1]}, read its EDID and laid both outputs out")
        return 0


if __name__ == "__main__":
    sys.exit(main())
