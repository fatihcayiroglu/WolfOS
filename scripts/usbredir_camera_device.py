#!/usr/bin/env python3
"""A USB camera with a microphone, in software, that QEMU plugs into a guest.

QEMU has no camera. This one (`usbredir_device`) is a high-speed device of the
USB Video Class 1.1: uncompressed YUY2 on an isochronous endpoint, in sizes
and paces of which not all fit the settings it has, and beside them a format
nobody asked for. Its microphone is of the USB Audio Class 1.

Every fourth picture is broken, in one way or another, and has a colour that
no whole one has.
"""
import struct
import threading
import time

from usbredir_audio_device import ALT_STATUS, GET_ALT, ISO, ISO_STATUS, SET_ALT, START_ISO, STOP_ISO
from usbredir_device import Device, SUCCESS, descriptor

VENDOR, PRODUCT = 0x1209, 0x5734
VIDEO, SOUND = 0x81, 0x82
YUY2 = bytes.fromhex("5955593200001000800000aa00389b71")
NV12 = b"NV12" + YUY2[4:]
MS = 10_000  # in units of 100 ns
SIZES = {1: (640, 480), 2: (320, 240), 3: (160, 120)}
PACES = [33 * MS, 100 * MS, 200 * MS]
FORMAT = 2
# The packets of settings 1 to 3 of the interface of pictures.
SETTINGS = {1: 512, 2: 1024, 3: 3072}
SAMPLE = 12345
MICROPHONE = struct.pack("<h", SAMPLE) * 48
HEADER = 12
BROKEN_U = 240


def picture(width, height, number):
    """Picture `number` in YUY2: a ramp across, bands down, and a colour that
    says which of sixteen it is."""
    u = BROKEN_U if number % 4 == 3 else 64 + number % 16 * 8
    rows = []
    for y in range(height):
        v = 64 + y // 16 * 4 % 128
        rows.append(b"".join(bytes([16 + x * 219 // width, u, 16 + (x + 1) * 219 // width, v]) for x in range(0, width, 2)))
    return b"".join(rows)


def rgb(yuyv):
    """The same in red, green and blue, as the guest shows it."""
    out = bytearray()
    for at in range(0, len(yuyv), 4):
        y0, u, y1, v = yuyv[at:at + 4]
        u, v = u - 128, v - 128
        for y in (y0, y1):
            y = 298 * (y - 16) + 128
            out += bytes(min(255, max(0, part >> 8)) for part in (y + 409 * v, y - 100 * u - 208 * v, y + 516 * u))
    return bytes(out)


def frame(index, width, height, paces):
    return descriptor(0x24, 5, index, 0, *struct.pack("<HHIIII", width, height, 1, 1, width * height * 2, paces[0]),
                      len(paces), *struct.pack(f"<{len(paces)}I", *paces))


def video_format(index, guid, frames):
    return descriptor(0x24, 4, index, frames, *guid, 16, 1, 0, 0, 0, 0)


def configuration():
    formats = b"".join([
        video_format(1, NV12, 1), frame(1, 320, 240, PACES),
        video_format(FORMAT, YUY2, len(SIZES)), *(frame(index, *size, PACES) for index, size in SIZES.items()),
    ])
    streams = descriptor(0x24, 1, 2, *struct.pack("<H", 15 + len(formats)), VIDEO, 0, 2, 0, 0, 0, 1, 0, 0) + formats
    units = descriptor(0x24, 2, 1, *struct.pack("<H", 0x201), 0, 0) + descriptor(0x24, 3, 2, 1, 1, 0, 1, 0)
    body = b"".join([
        descriptor(11, 0, 2, 0x0E, 3, 0, 0),
        descriptor(4, 0, 0, 0, 0x0E, 1, 0, 0),
        descriptor(0x24, 1, 0x10, 1, 13 + len(units), 0, *struct.pack("<I", 48_000_000), 1, 1), units,
        descriptor(4, 1, 0, 0, 0x0E, 2, 0, 0), streams,
        *(descriptor(4, 1, setting, 1, 0x0E, 2, 0, 0)
          + descriptor(5, VIDEO, 5, *struct.pack("<H", min(size, 1024) | (size // 1024 - 1 if size > 1024 else 0) << 11), 1)
          for setting, size in SETTINGS.items()),
        descriptor(11, 2, 2, 1, 2, 0, 0),
        descriptor(4, 2, 0, 0, 1, 1, 0, 0),
        descriptor(0x24, 1, 0, 1, 30, 0, 1, 3), descriptor(0x24, 2, 1, 1, 2, 0, 1, 0, 0, 0, 0), descriptor(0x24, 3, 2, 1, 1, 0, 1, 0),
        descriptor(4, 3, 0, 0, 1, 2, 0, 0),
        descriptor(4, 3, 1, 1, 1, 2, 0, 0), descriptor(0x24, 1, 2, 1, 1, 0),
        descriptor(0x24, 2, 1, 1, 2, 16, 1, *(48000).to_bytes(3, "little")),
        descriptor(5, SOUND, 0xD, 96, 0, 4, 0, 0), descriptor(0x25, 1, 0, 0, 0, 0),
    ])
    return struct.pack("<BBHBBBBB", 9, 2, 9 + len(body), 4, 1, 0, 0x80, 250) + body


DEVICE = struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, 0xEF, 2, 1, 64, VENDOR, PRODUCT, 0x100, 0, 0, 0, 1)


def payload(size, pace):
    """The most a packet has to hold for these pictures: they take four fifths
    of the time."""
    width, height = SIZES[size]
    packets = pace // 1250 * 4 // 5
    return HEADER + -(-width * height * 2 // packets)


class Webcam(Device):
    NAME = b"WolfOS camera"
    CLASS = (0xEF, 2, 1)
    IDENTITY = (VENDOR, PRODUCT, 0x100)
    INTERFACES = ((0, 0x0E, 1, 0), (1, 0x0E, 2, 0), (2, 1, 1, 0), (3, 1, 2, 0))

    def __init__(self, listener):
        self.committed = []  # what the guest settled on, size and pace
        self.kept = {}
        super().__init__(listener)
        threading.Thread(target=self.tick, daemon=True).start()

    def reset(self):
        self.alternates = {number: 0 for number in range(4)}
        self.streaming = set()
        self.probe = bytes(34)
        self.number = 0
        self.turn = 0
        self.packets = iter(())
        self.wait = 0
        self.passed = 0

    def endpoint_map(self):
        endpoints = {}
        if self.alternates[1]:
            endpoints[VIDEO] = (1, 1, 1, SETTINGS[self.alternates[1]])
        if self.alternates[3]:
            endpoints[SOUND] = (1, 8, 3, 96)
        return endpoints

    def answer(self, kind, request, value, index, length, data):
        if (kind, request) == (0x80, 6):
            return {1: DEVICE, 2: configuration()}.get(value >> 8)
        if index == 1 and (kind, request) == (0x21, 1) and value in (0x100, 0x200) and len(data) == 34:
            form, size, pace = struct.unpack_from("<BBI", data, 2)
            if form != FORMAT or size not in SIZES or pace not in PACES:
                return None
            if value == 0x200:
                if data != self.probe:
                    return None
                self.committed.append((SIZES[size], pace // MS))
            width, height = SIZES[size]
            self.probe = data[:18] + struct.pack("<II", width * height * 2, payload(size, pace)) + data[26:]
            return b""
        if index == 1 and (kind, request, value) == (0xA1, 0x81, 0x100):
            return self.probe
        return None

    def bytes_of(self, number):
        form, size, _ = struct.unpack_from("<BBI", self.probe, 2)
        number = number % 4 + 16 if number % 4 == 3 else number % 16
        return self.kept.setdefault((size, number), picture(*SIZES[size], number))

    def cut(self):
        """The packets of one picture after the other, and None when there is
        nothing to say."""
        while True:
            _, size, pace = struct.unpack_from("<BBI", self.probe, 2)
            room = payload(size, pace) - HEADER
            image = self.bytes_of(self.number)
            parts = [image[at:at + room] for at in range(0, len(image), room)]
            broken = self.number % 4 == 3
            way = self.number // 4 % 3
            for at, part in enumerate(parts):
                last = at == len(parts) - 1
                bad = broken and at == len(parts) // 2
                if bad and way == 0:
                    continue
                flags = 0x80 | self.turn | (2 if last else 0) | (0x40 if bad and way == 1 else 0)
                if bad and way == 2:
                    part = part[:-4]
                yield bytes([HEADER, flags]) + bytes(HEADER - 2) + part
            self.number += 1
            self.turn ^= 1
            for _ in range(pace // 1250 - len(parts)):
                yield bytes([HEADER, 0x80 | self.turn]) + bytes(HEADER - 2)

    def pace(self, microframes):
        out = []
        for _ in range(microframes):
            self.passed += 1
            if VIDEO in self.streaming:
                out.append((VIDEO, next(self.packets)))
            if SOUND in self.streaming and self.passed % 8 == 0:
                out.append((SOUND, MICROPHONE))
        for endpoint, data in out:
            self.send(ISO, struct.pack("<BBH", endpoint, SUCCESS, len(data)) + data)

    def tick(self):
        told = time.monotonic()
        while not self.failure:
            time.sleep(0.004)
            with self.lock:
                now = time.monotonic()
                if not self.connected or not self.streaming:
                    told = now
                    continue
                microframes = int((now - told) * 8000)
                told += microframes / 8000
                try:
                    self.pace(min(microframes, 800))
                except OSError:
                    return  # QEMU ended

    def message(self, kind, ident, body):
        if kind == SET_ALT:
            interface, setting = body[0], body[1]
            self.alternates[interface] = setting
            self.streaming.discard({1: VIDEO, 3: SOUND}.get(interface))
            self.endpoints()
            self.send(ALT_STATUS, bytes([SUCCESS, interface, setting]), ident)
        elif kind == GET_ALT:
            self.send(ALT_STATUS, bytes([SUCCESS, body[0], self.alternates[body[0]]]), ident)
        elif kind == START_ISO:
            endpoint = body[0]
            self.send(ISO_STATUS, bytes([SUCCESS, endpoint]), ident)
            self.streaming.add(endpoint)
            if endpoint == VIDEO:
                size, pace = struct.unpack_from("<BI", self.probe, 3)
                if payload(size, pace) > SETTINGS[self.alternates[1]]:
                    raise ValueError("the guest's setting is too small")
                self.packets = self.cut()
        elif kind == STOP_ISO:
            self.streaming.discard(body[0])
            self.send(ISO_STATUS, bytes([SUCCESS, body[0]]), ident)
        else:
            super().message(kind, ident, body)
