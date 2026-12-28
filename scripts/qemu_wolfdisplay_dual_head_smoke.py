#!/usr/bin/env python3
"""WolfDisplay's second head on QEMU's VirtIO-GPU (ADR-0390, ADR-0391).

QEMU gets one virtio-vga with two outputs, the first at 1024x768. With no
display backend QEMU keeps output 1 disabled, so this script serves output
1 over VNC on the loopback address and, as a VNC client, asks for a
1024x768 desktop on it (RFB SetDesktopSize) before the guest runs. QEMU
then reports the second head enabled at that size and builds its EDID.

The kernel must find both scanouts in the device's configuration and in
GET_DISPLAY_INFO, read the second scanout's EDID as the queue's third
completion, and lay both outputs out with WolfDisplay. Then it draws one
extended desktop picture across both heads, each from its own resource,
and mirrors it by showing the first head's resource on the second. At each
stage this script screendumps both heads through QMP and checks every
pixel against its own copy of the picture.
"""
from pathlib import Path
import argparse
import json
import re
import os
import select
import socket
import struct
import subprocess
import sys
import tempfile
import time

from qemu_virtio_gpu_edid_live_smoke import (EDID, MONITOR_ID, MONITOR_NAME, TEST_OK,
                                            validate_scale_preview)
from qemu_virtio_gpu_pci_smoke import DUAL_HEAD_FRAMES, display_info_pattern, validate as validate_gpu

DISPLAY_INFO = display_info_pattern(DUAL_HEAD_FRAMES)

FIRST = (1024, 768)
SECOND = (1024, 768)
# The second monitor's sizes while it is changed: smaller, then larger than
# its 1024x768 start, then back.
RESIZED = (800, 600)
GROWN = (1600, 900)
# Commands per head: create, attach, 12 transfer bands, set scanout, flush;
# the mirror's set and flush; for each of the two display changes a
# GET_DISPLAY_INFO and a GET_EDID. On the resize scanout 1 goes off, its
# resource is detached and released, and an 800x600 one is created,
# attached, sent in one transfer, shown and flushed; on the grow the same
# with a 1600x900 one; on the restore the same with a 1024x768 one in its
# 12 bands. At the end two scanouts off, two detach and unref.
DRAW_COMMANDS = 2 * 16 + 2 + 3 * 2 + 2 * (3 + 3 + 2) + (3 + 14 + 2) + 2 + 4
DRAW_PIXELS = 2 * 1024 * 768 + RESIZED[0] * RESIZED[1] + GROWN[0] * GROWN[1] + 1024 * 768
# The pointer moves 5 pixels right from scanout 0's last column, 10 down.
POINTER_STEP = 5
POINTER_Y = 10

EDID_DUAL = re.compile(EDID.pattern.replace("notify_writes=2", "notify_writes=3")
                       .replace("frames_allocated=5", f"frames_allocated={DUAL_HEAD_FRAMES}")
                       .replace("frames_released=5", f"frames_released={DUAL_HEAD_FRAMES}"))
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
    r"pointer_to=([0-9]+):([0-9]+),([0-9]+) drawn=1"
)
DRAWN = (f"WOLFOS_WOLFDISPLAY_DRAWN heads=2 resources=5 width=1024 height=768 pixels={DRAW_PIXELS} "
         f"commands={DRAW_COMMANDS} captures=5 extended=1 mirrored=1 display_changes=3 generation=4 "
         f"scanouts_disabled=2 resources_released=5 "
         f"frames_allocated={DUAL_HEAD_FRAMES} frames_released={DUAL_HEAD_FRAMES}")
STAGES = ["extended", "mirrored", "resized", "grown", "restored"]
HOTPLUG = {"resize": RESIZED, "grow": GROWN, "restore": SECOND}
ACKS = {"extended": b"E", "mirrored": b"M", "resized": b"R", "grown": b"G", "restored": b"S"}
RECONFIGURED = re.compile(
    r"WOLFOS_WOLFDISPLAY_RECONFIGURED stage=(resized|grown|restored) events=1 generation=([0-9]+) "
    r"scanout1=([0-9]+)x([0-9]+) enabled=1 edid_preferred=([0-9]+)x([0-9]+) refresh_millihz=([0-9]+) "
    r"extended1=([0-9]+),([0-9]+),([0-9]+)x([0-9]+) bounds=([0-9]+)x([0-9]+) shown=([01])"
)


def scene(x: int, y: int) -> tuple[int, int, int]:
    """The kernel's extended desktop picture, as red, green and blue."""
    return (x >> 3) & 0xFF, (y >> 2) & 0xFF, 0x40 | (((x ^ y) >> 5) & 0x3F)


def expected_head(origin_x: int, width: int, height: int) -> bytes:
    return bytes(c for y in range(height) for x in range(width) for c in scene(origin_x + x, y))


def ppm(path: Path) -> tuple[int, int, bytes]:
    data = path.read_bytes()
    # One blank ends the header: a first pixel may look like another.
    header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", data)
    if header is None:
        raise ValueError("not a P6 screendump")
    width, height = int(header[1]), int(header[2])
    pixels = data[header.end():]
    if len(pixels) != width * height * 3:
        raise ValueError("short screendump")
    return width, height, pixels


def check_capture(stage: str, shots: list[tuple[int, int, bytes]], grow=GROWN, resize=RESIZED) -> str | None:
    """None when each head shows its part of the picture for `stage`."""
    if len(shots) != 2:
        return f"{stage}: expected exactly two screendumps"
    origins = {"extended": [0, FIRST[0]], "mirrored": [0, 0], "resized": [0, FIRST[0]], "grown": [0, FIRST[0]],
               "restored": [0, FIRST[0]]}[stage]
    # On each display change the second head is drawn again at its new size.
    sizes = [FIRST, {"resized": resize, "grown": grow}.get(stage, SECOND)]
    for head, ((width, height, pixels), origin, size) in enumerate(zip(shots, origins, sizes)):
        if (width, height) != size:
            return f"{stage}: head {head} is {width}x{height}, want {size[0]}x{size[1]}"
        if pixels != expected_head(origin, width, height):
            return f"{stage}: head {head} does not show the desktop from x={origin}"
    return None


def one(lines, prefix, pattern):
    found = [(i, pattern.fullmatch(line)) for i, line in enumerate(lines) if line.startswith(prefix)]
    if len(found) != 1 or found[0][1] is None:
        return None, None
    return found[0]


def check_dual(output: str, grow=GROWN, resize=RESIZED) -> str | None:
    """None when the two heads and their layout are what QEMU was given."""
    lines = output.splitlines()
    if any(mark in line for line in lines for mark in ("WOLFOS_WOLFDISPLAY_DUAL_HEAD_FAIL", "WOLFOS_WOLFDISPLAY_DRAW_FAIL", "EDID_LIVE_FAIL")):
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
    captures = [line for line in lines if line.startswith("WOLFOS_WOLFDISPLAY_CAPTURE ")]
    if captures != [f"WOLFOS_WOLFDISPLAY_CAPTURE stage={stage}" for stage in STAGES]:
        return "the kernel did not stop for exactly the extended and mirrored captures"
    pixels = (DRAW_PIXELS - GROWN[0] * GROWN[1] + grow[0] * grow[1]
              - RESIZED[0] * RESIZED[1] + resize[0] * resize[1])
    drawn = DRAWN.replace(f"pixels={DRAW_PIXELS}", f"pixels={pixels}")
    if lines.count(drawn) != 1 or not li < lines.index(drawn) < lines.index(TEST_OK):
        return "the drawing summary is missing or wrong"
    large = [line for line in lines if line.startswith("WOLFOS_WOLFDISPLAY_LARGE_BACKING ")]
    pages = (grow[0] * grow[1] * 4 + 4095) // 4096
    if pages > 2025:
        want = f"WOLFOS_WOLFDISPLAY_LARGE_BACKING frames_allocated={pages} frames_released={pages} reset=1"
        if large != [want] or not lines.index(want) < lines.index(drawn):
            return "large-mode backing was not fully reaped after reset"
    elif large:
        return "unexpected large-mode backing allocation"
    if [line for line in lines if line.startswith("WOLFOS_WOLFDISPLAY_HOTPLUG ")] != [
            f"WOLFOS_WOLFDISPLAY_HOTPLUG stage={stage}" for stage in HOTPLUG]:
        return "the kernel did not wait for exactly the resize, the grow and the restore"
    changes = [RECONFIGURED.fullmatch(line) for line in lines if line.startswith("WOLFOS_WOLFDISPLAY_RECONFIGURED ")]
    if len(changes) != 3 or None in changes:
        return "the three reconfigurations are missing or malformed"
    for change, (stage, size, generation, shown) in zip(
            changes, (("resized", resize, 2, 1), ("grown", grow, 3, 1), ("restored", SECOND, 4, 1))):
        got = (change.group(1), int(change.group(2)), *map(int, change.groups()[2:6]))
        if got != (stage, generation, *size, *size) or not 1000 <= int(change.group(7)) <= 1_000_000:
            return f"{stage}: the device reported {got}, expected {size[0]}x{size[1]} at generation {generation}"
        place = tuple(map(int, change.groups()[7:14]))
        if place != (FIRST[0], 0, *size, FIRST[0] + size[0], max(FIRST[1], size[1]), shown):
            return f"{stage}: the layout is {place}"
    enabled, w0, h0 = map(int, display.groups())
    if enabled != 1 or (int(edid.group(3)), int(edid.group(4))) != (w0, h0) or (w0, h0) != FIRST:
        return f"scanout 0 is {w0}x{h0}, not enabled at {FIRST[0]}x{FIRST[1]} and its EDID's preferred size"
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
    set_desktop_size(sock, width, height)
    return sock


def set_desktop_size(sock: socket.socket, width: int, height: int) -> None:
    """RFB SetDesktopSize: one screen of width x height."""
    screen = struct.pack(">IHHHHI", 0, 0, 0, width, height, 0)
    sock.sendall(struct.pack(">BxHHBx", 251, width, height, 1) + screen)


def free_display() -> int:
    for display in range(20, 80):
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", 5900 + display)) != 0:
                return display
    raise RuntimeError("no free VNC display")


class Qmp:
    def __init__(self, endpoint: Path | socket.socket):
        if isinstance(endpoint, socket.socket):
            self.sock = endpoint
        else:
            self.sock = socket.socket(socket.AF_UNIX)
            self.sock.settimeout(30)
            self.sock.connect(str(endpoint))
        self.sock.settimeout(30)
        self.reader = self.sock.makefile("rb")
        greeting = self.reader.readline()
        if not greeting or "QMP" not in json.loads(greeting):
            self.close()
            raise ConnectionError("missing QMP greeting")
        self.run("qmp_capabilities")

    def close(self):
        self.reader.close()
        self.sock.close()

    def run(self, name: str, **arguments):
        """What the command returns."""
        message = {"execute": name, "arguments": arguments} if arguments else {"execute": name}
        self.sock.sendall((json.dumps(message) + "\n").encode())
        while True:
            line = self.reader.readline()
            if not line:
                raise ConnectionError(f"QMP closed during {name}")
            reply = json.loads(line)
            if "error" in reply:
                raise ConnectionError(f"QMP {name}: {reply['error']}")
            if "return" in reply:
                return reply["return"]


def connected_loopback() -> tuple[socket.socket, socket.socket]:
    """A private connected TCP pair; no QMP listener remains open."""
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        host = socket.create_connection(listener.getsockname(), timeout=10)
        try:
            guest, peer = listener.accept()
            if peer != host.getsockname():
                guest.close()
                raise ConnectionError("unexpected local QMP peer")
        except BaseException:
            host.close()
            raise
    return host, guest


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("iso", type=Path)
    parser.add_argument("--connected-qmp", action="store_true")
    parser.add_argument("--resize", choices=("800x600", "640x480"), default="800x600")
    parser.add_argument("--grow", choices=("1600x900", "2560x1440", "3840x2160", "5120x2880", "7680x4320"), default="1600x900")
    args = parser.parse_args()
    if not args.iso.is_file():
        parser.error("ISO is missing")
    tcp = args.connected_qmp
    grow = tuple(map(int, args.grow.split("x")))
    resize = tuple(map(int, args.resize.split("x")))
    hotplug = {**HOTPLUG, "grow": grow, "resize": resize}
    with tempfile.TemporaryDirectory(prefix="wolfos-dual-head-") as work:
        control = Path(work) / "qmp.sock"
        display = free_display()
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
            "-vga", "none", "-device", f"virtio-vga,max_outputs=2,xres={FIRST[0]},yres={FIRST[1]},id=gpu",
            "-cdrom", str(args.iso.resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-vnc", f"127.0.0.1:{display},display=gpu,head=1",
            "-S", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        host = guest = None
        try:
            if tcp:
                host, guest = connected_loopback()
                cmd += ["-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}",
                        "-mon", "chardev=wolfqmp,mode=control"]
            else:
                cmd += ["-qmp", f"unix:{control},server=on,wait=off"]
            qemu = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE,
                                    pass_fds=(guest.fileno(),) if guest is not None else ())
        except (OSError, RuntimeError) as error:
            if host is not None:
                host.close()
            print(f"FAIL: unable to launch QEMU: {error}")
            return 1
        finally:
            if guest is not None:
                guest.close()
        client = None
        qmp = None
        output = bytearray()
        verdicts = []
        try:
            if host is None:
                for _ in range(100):
                    if control.exists():
                        break
                    time.sleep(0.1)
            qmp = Qmp(host if host is not None else control)
            client = rfb_set_desktop_size(5900 + display, *SECOND)
            time.sleep(1)
            qmp.run("cont")
            deadline = time.monotonic() + 180
            pending = bytearray()
            while True:
                # Do not block indefinitely in read() when QEMU stops
                # producing serial output. Keep all bytes for diagnostics.
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([qemu.stdout], [], [], remaining)[0]:
                    raise TimeoutError("no exit within 180 s")
                chunk = os.read(qemu.stdout.fileno(), 65536)
                if not chunk:
                    break
                output += chunk
                pending.extend(chunk)
                while b"\n" in pending:
                    raw, _, rest = pending.partition(b"\n")
                    pending = bytearray(rest)
                    text = raw.decode(errors="replace").rstrip("\r")
                    # This terminal failure is emitted after the guest's
                    # display-info reset and reclamation attempt. Keep the
                    # preceding diagnostics, but do not wait for a halted
                    # failed proof to produce a successful debug-exit.
                    if text == "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_FAILED":
                        raise RuntimeError("guest rejected the display-info proof")
                    if text.startswith("WOLFOS_WOLFDISPLAY_HOTPLUG stage="):
                        stage = text.split("=", 1)[1]
                        if stage not in hotplug or client is None:
                            raise ValueError(f"unknown display change {stage}")
                        set_desktop_size(client, *hotplug[stage])
                        continue
                    if text.startswith("WOLFOS_WOLFDISPLAY_CAPTURE stage="):
                        stage = text.split("=", 1)[1]
                        if stage not in STAGES:
                            raise ValueError(f"unknown capture stage {stage}")
                        shots = []
                        for head in (0, 1):
                            path = Path(work) / f"{stage}-{head}.ppm"
                            qmp.run("screendump", filename=str(path), device="gpu", head=head)
                            shots.append(ppm(path))
                        verdicts.append(check_capture(stage, shots, grow, resize))
                        qemu.stdin.write(ACKS[stage])
                        qemu.stdin.flush()
            code = qemu.wait(timeout=30)
        except (OSError, RuntimeError, ValueError, TimeoutError, subprocess.TimeoutExpired) as error:
            qemu.kill()
            qemu.wait()
            print(output.decode(errors="replace"))
            print(f"FAIL: dual-head QEMU run: {error}")
            return 1
        finally:
            if client is not None:
                client.close()
            if qmp is not None:
                qmp.close()
            elif host is not None:
                host.close()
        text = output.decode(errors="replace").replace("\r\n", "\n")
        print(text)
        if not validate_gpu(text, code, require_display_info=True, display_frames=DUAL_HEAD_FRAMES):
            print("FAIL: the VirtIO-GPU and GET_DISPLAY_INFO proof is missing")
            return 1
        if not validate_scale_preview(text, DUAL_HEAD_FRAMES, notify_writes=3):
            print("FAIL: scanout 0's display-scale preview is missing or inconsistent")
            return 1
        monitors = [row for row in text.splitlines()
                    if row.startswith(("WOLFOS_VIRTIO_GPU_MONITOR_ID ", "WOLFOS_VIRTIO_GPU_MONITOR_NAME "))]
        if monitors != [MONITOR_ID, MONITOR_NAME]:
            print("FAIL: scanout 0's QEMU monitor identification is missing")
            return 1
        problem = check_dual(text, grow, resize)
        if problem:
            print(f"FAIL: {problem}")
            return 1
        if len(verdicts) != len(STAGES) or any(verdicts):
            print(f"FAIL: screendumps: {[v for v in verdicts if v] or 'missing'}")
            return 1
        print("PASS: WolfDisplay drew one extended desktop across QEMU's two heads and mirrored it, drew the "
              f"second head again at {resize[0]}x{resize[1]} and then at {grow[0]}x{grow[1]} as its monitor changed size, and at 1024x768 "
              "when it came back; "
              "every pixel of the screendumps at all five stages matched")
        return 0


if __name__ == "__main__":
    sys.exit(main())
