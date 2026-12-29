#!/usr/bin/env python3
"""A precision touchpad, in software, that QEMU plugs into a guest.

QEMU has no USB touchpad. This device (`usbredir_device`) is a full-speed HID
one like a laptop's: a mouse until its host writes Input Mode 3 into a feature
report, and then a pad of 100 by 60 millimetres that tells of up to five
fingers, two in a report, so that three take two reports. It carries the
256-byte certificate report that such pads have, and shares its mode's report
with the switches that its host has to leave on.

As a `Screen` it is a touch screen of the same size, which tells of fingers
in the same way and has no button.
"""
import struct
import threading
import time

from usbredir_device import Device, SPEED_FULL, SUCCESS, descriptor

START_INTERRUPT, STOP_INTERRUPT, INTERRUPT_STATUS = 15, 16, 17
INTERRUPT = 103
IN = 0x81
VENDOR, PRODUCT = 0x1209, 0x5733
MOUSE, PAD, MAXIMUM, CERTIFICATE, MODE = 1, 4, 5, 6, 7
SLOTS = 2
PERIOD = 0.008

FINGER = bytes([
    0x05, 0x0d, 0x09, 0x22, 0xa1, 0x02,  # Digitizer: Finger
    0x15, 0, 0x25, 1, 0x09, 0x47, 0x09, 0x42, 0x95, 2, 0x75, 1, 0x81, 0x02,  # Confidence, Tip Switch
    0x95, 1, 0x75, 6, 0x25, 0x3f, 0x09, 0x51, 0x81, 0x02,  # Contact Identifier
    0x05, 0x01, 0x75, 16, 0x26, 0xa0, 0x0f, 0x55, 0x0e, 0x65, 0x11,  # 0 to 4000, in 10^-2 cm
    0x35, 0, 0x46, 0xe8, 0x03, 0x09, 0x30, 0x81, 0x02,  # X, 10.00 cm
    0x46, 0x58, 0x02, 0x09, 0x31, 0x81, 0x02, 0xc0,  # Y, 6.00 cm
])
REPORT = bytes([
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, MOUSE, 0x09, 0x01, 0xa1, 0x00,
    0x05, 0x09, 0x19, 1, 0x29, 8, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 8, 0x81, 0x02,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f, 0x75, 8, 0x95, 2, 0x81, 0x06, 0xc0, 0xc0,
    0x05, 0x0d, 0x09, 0x05, 0xa1, 0x01, 0x85, PAD,
]) + FINGER * SLOTS + bytes([
    0x05, 0x0d, 0x55, 0x0c, 0x66, 0x01, 0x10, 0x27, 0xff, 0xff, 0, 0, 0x75, 16, 0x95, 1, 0x09, 0x56, 0x81, 0x02,  # Scan Time
    0x25, 0x7f, 0x75, 7, 0x09, 0x54, 0x81, 0x02,  # Contact Count
    0x05, 0x09, 0x09, 0x01, 0x25, 1, 0x75, 1, 0x81, 0x02,  # the pad's button
    0x05, 0x0d, 0x85, MAXIMUM, 0x09, 0x55, 0x25, 0x0f, 0x75, 8, 0xb1, 0x02,
    0x06, 0x00, 0xff, 0x85, CERTIFICATE, 0x09, 0xc5, 0x26, 0xff, 0x00, 0x96, 0x00, 0x01, 0xb1, 0x02, 0xc0,
    0x05, 0x0d, 0x09, 0x0e, 0xa1, 0x01, 0x85, MODE, 0x09, 0x22, 0xa1, 0x02, 0x09, 0x52, 0x25, 0x0a, 0x95, 1, 0xb1, 0x02, 0xc0,
    0x09, 0x22, 0xa1, 0x00, 0x09, 0x57, 0x09, 0x58, 0x25, 1, 0x75, 1, 0x95, 2, 0xb1, 0x02, 0x95, 6, 0xb1, 0x03, 0xc0, 0xc0,
])
DEVICE = struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, 0, 0, 0, 64, VENDOR, PRODUCT, 0x100, 0, 0, 0, 1)
BODY = (descriptor(4, 0, 0, 1, 3, 0, 0, 0) + descriptor(0x21, 0x11, 1, 0, 1, 0x22, *struct.pack("<H", len(REPORT)))
        + descriptor(5, IN, 3, 64, 0, 4))
CONFIGURATION = struct.pack("<BBHBBBBB", 9, 2, 9 + len(BODY), 1, 1, 0, 0xA0, 50) + BODY


def reports(fingers, pressed, scan):
    """The reports of one frame of (id, x, y), or (id, None, None) for one
    that was lifted, in tenths of a millimetre."""
    out = []
    for at in range(0, max(len(fingers), 1), SLOTS):
        body = b""
        for ident, x, y in (fingers[at:at + SLOTS] + [(None, 0, 0)] * SLOTS)[:SLOTS]:
            there = ident is not None and x is not None
            flags = 0 if ident is None else ident << 2 | 1 | there << 1
            body += struct.pack("<BHH", flags, *((int(x * 4), int(y * 20 / 3)) if there else (0, 0)))
        count = len(fingers) if at == 0 else 0
        out.append(bytes([PAD]) + body + struct.pack("<HB", scan & 0xffff, count | pressed << 7))
    return out


class Pad(Device):
    NAME = b"WolfOS touchpad"
    SPEED = SPEED_FULL
    IDENTITY = (VENDOR, PRODUCT, 0x100)
    INTERFACES = ((0, 3, 0, 0),)
    REPORT = REPORT
    FINGERS = 3  # the Input Mode in which it tells of them

    def __init__(self, listener, refuses=False):
        # Whether it will not be told to be more than a mouse.
        self.refuses = refuses
        self.modes = []
        self.polled = threading.Event()
        super().__init__(listener)

    def reset(self):
        self.mode = 0
        self.sequence = 0
        self.scan = 0
        self.down = set()
        self.polled.clear()

    def endpoint_map(self):
        return {IN: (3, 4, 0, 64)}

    def answer(self, kind, request, value, index, length, data):
        if (kind, request) == (0x80, 6):
            return {1: DEVICE, 2: CONFIGURATION}.get(value >> 8)
        if (kind, request, value) == (0x81, 6, 0x2200):
            return self.REPORT
        if (kind, request, value) == (0x21, 9, 0x300 | MODE):
            self.modes.append(bytes(data))
            if self.refuses or len(data) != 3 or data[0] != MODE:
                return None
            self.mode = data[1] if data[2] & 3 == 3 else 0
            return b""
        return None  # Set Idle, among others

    def message(self, kind, ident, body):
        if kind == START_INTERRUPT:
            self.send(INTERRUPT_STATUS, bytes([SUCCESS, body[0]]), ident)
            self.polled.set()
        elif kind == STOP_INTERRUPT:
            self.polled.clear()
            self.send(INTERRUPT_STATUS, bytes([SUCCESS, body[0]]), ident)
        else:
            super().message(kind, ident, body)

    def report(self, data):
        if not self.polled.wait(10):
            raise TimeoutError("the guest does not ask for reports")
        with self.lock:
            self.send(INTERRUPT, struct.pack("<BBH", IN, SUCCESS, len(data)) + data, self.sequence)
            self.sequence += 1
        time.sleep(PERIOD / 2)

    def move(self, dx, dy, buttons=0):
        """As a mouse."""
        self.report(struct.pack("<BBbb", MOUSE, buttons, dx, dy))

    def frame(self, places, pressed=False):
        """Fingers at these places, in tenths of a millimetre."""
        if self.mode != self.FINGERS:
            raise ValueError(f"the pad is in mode {self.mode}")
        lifted = [(ident, None, None) for ident in sorted(self.down) if ident >= len(places)]
        self.down = set(range(len(places)))
        self.scan += int(PERIOD * 10000)
        for data in reports([(ident, x, y) for ident, (x, y) in enumerate(places)] + lifted, pressed, self.scan):
            self.report(data)
        time.sleep(PERIOD / 2)

    def lift(self):
        self.frame([])

    def tap(self, fingers=1):
        for _ in range(4):
            self.frame([(200 + 200 * n, 300) for n in range(fingers)])
        self.lift()

    def go(self, start, by, steps=30, pressed=False):
        """All fingers from `start`, each by `by` a frame."""
        for step in range(steps + 1):
            self.frame([(x + by[0] * step, y + by[1] * step) for x, y in start], pressed)

    def stroke(self, start, by, steps=30):
        self.go(start, by, steps)
        self.lift()


class Screen(Pad):
    NAME = b"WolfOS touch screen"
    # Digitizer: Touch Screen in the place of Touch Pad.
    REPORT = REPORT.replace(bytes([0x05, 0x0d, 0x09, 0x05]), bytes([0x05, 0x0d, 0x09, 0x04]))
    FINGERS = 2
    WIDE, HIGH = 1000, 600

    def place(self, x, y, width, height):
        """The middle of a pixel of a picture this large that fills it, as a
        finger's place; it need not be a whole one."""
        return (x + 0.5) * self.WIDE / width, (y + 0.5) * self.HIGH / height
