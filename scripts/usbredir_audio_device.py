#!/usr/bin/env python3
"""A USB Audio Class 2 headset, in software, that QEMU plugs into a guest.

QEMU's own usb-audio is a full-speed UAC1 speaker. This device
(`usbredir_device`) is a high-speed UAC2 headset: an asynchronous sink with a feedback
endpoint, one 24-bit microphone, a clock behind a selector, and feature
units, one of which it refuses to describe.

While the guest plays, its packets, one every microframe, pace the microphone
and the feedback, so a slow host delays both ways alike and loses nothing.
While it only records there are none: the host's clock paces the microphone
then, if `own_clock` is asked for.
"""
import struct
import threading
import time

from usbredir_device import Device, SUCCESS, descriptor

SET_ALT, GET_ALT, ALT_STATUS = 9, 10, 11
START_ISO, STOP_ISO, ISO_STATUS = 12, 13, 14
ISO = 102

VENDOR, PRODUCT = 0x1209, 0x5732
OUT, FEEDBACK, IN = 0x01, 0x81, 0x82
CLOCK, SELECTOR, SPEAKER, MIC = 9, 10, 2, 5
# The sink asks for 48.25 frames a millisecond: 6 + 1/32 a microframe.
FRAMES_PER_MS = 48.25
FEEDBACK_VALUE = struct.pack("<I", int(FRAMES_PER_MS / 8 * 65536))
MIC_FRAMES = 6  # each microframe, 48 kHz


def mic(i):
    """The microphone's sample `i`, 16 bits; never 0."""
    value = i * 37 % 65535 + 1
    return value - 65536 if value > 32767 else value


def interface(number, alternate, endpoints, subclass):
    return descriptor(4, number, alternate, endpoints, 1, subclass, 0x20, 0)


def configuration():
    zeros = [0] * 4
    units = b"".join([
        descriptor(0x24, 0x0A, CLOCK, 1, 3, 0, 0),
        descriptor(0x24, 0x0B, SELECTOR, 1, CLOCK, 0, 0),
        descriptor(0x24, 2, 1, 1, 1, 0, SELECTOR, 2, *zeros, *zeros),
        descriptor(0x24, 6, SPEAKER, 1, 0xF, 0, 0, 0, *zeros, *zeros, 0),
        descriptor(0x24, 3, 3, 1, 3, 0, SPEAKER, SELECTOR, 0, 0, 0),
        descriptor(0x24, 2, 4, 1, 2, 0, CLOCK, 1, *zeros, *zeros),
        descriptor(0x24, 6, MIC, 4, *zeros, 0xC, 0, 0, 0, 0),
        descriptor(0x24, 3, 6, 1, 1, 0, MIC, CLOCK, 0, 0, 0),
    ])
    size = struct.pack("<H", 9 + len(units))
    pcm = [1, 1, 0, 0, 0]
    body = b"".join([
        descriptor(0x0B, 0, 3, 1, 0, 0x20, 0),
        interface(0, 0, 0, 1), descriptor(0x24, 1, 0, 2, 4, *size, 0), units,
        interface(1, 0, 0, 2),
        interface(1, 1, 2, 2), descriptor(0x24, 1, 1, 0, *pcm, 2, *zeros, 0), descriptor(0x24, 2, 1, 4, 24),
        descriptor(5, OUT, 5, 56, 0, 1), descriptor(0x25, 1, 0, 0, 0, 0, 0), descriptor(5, FEEDBACK, 0x11, 4, 0, 4),
        interface(2, 0, 0, 2),
        interface(2, 1, 1, 2), descriptor(0x24, 1, 6, 0, *pcm, 1, *zeros, 0), descriptor(0x24, 2, 1, 3, 24),
        descriptor(5, IN, 5, 24, 0, 1), descriptor(0x25, 1, 0, 0, 0, 0, 0),
    ])
    return struct.pack("<BBHBBBBB", 9, 2, 9 + len(body), 3, 1, 0, 0xC0, 50) + body


DEVICE = struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, 0xEF, 2, 1, 64, VENDOR, PRODUCT, 0x100, 0, 0, 0, 1)


class Headset(Device):
    NAME = b"WolfOS UAC2 headset"
    CLASS = (0xEF, 2, 1)
    IDENTITY = (VENDOR, PRODUCT, 0x100)
    INTERFACES = ((0, 1, 1, 0x20), (1, 1, 2, 0x20), (2, 1, 2, 0x20))

    def __init__(self, listener, own_clock=False):
        # What the guest did, for the host's checks.
        self.played = []  # one bytearray of S32 stereo per plugging in
        self.packets = []  # and its packets' frame counts
        super().__init__(listener)
        if own_clock:
            threading.Thread(target=self.tick, daemon=True).start()

    def plugged(self):
        self.played.append(bytearray())
        self.packets.append([])

    def endpoint_map(self):
        endpoints = {}
        if self.alternates[1]:
            endpoints |= {OUT: (1, 1, 1, 56), FEEDBACK: (1, 8, 1, 4)}
        if self.alternates[2]:
            endpoints |= {IN: (1, 1, 2, 24)}
        return endpoints

    def reset(self):
        self.alternates = {0: 0, 1: 0, 2: 0}
        self.streaming = set()
        self.rate = 44100
        self.spoken = 0
        self.owed = 0

    def answer(self, kind, request, value, index, length, data):
        entity = index >> 8
        if (kind, request) == (0x80, 6):
            return {1: DEVICE, 2: configuration()}.get(value >> 8)
        if (kind, value) == (0x21, 0x100) and request == 1 and entity == CLOCK and length == 4:
            self.rate = struct.unpack("<I", data)[0]
            return b""
        if (kind, value) == (0xA1, 0x100) and request == 1 and entity == CLOCK:
            return struct.pack("<I", self.rate)
        if (kind, request) == (0xA1, 2) and entity == SPEAKER and value == 0x200:
            return struct.pack("<Hhhh", 1, -32512, 0, 256)
        if (kind, request) == (0x21, 1) and entity == SPEAKER and value in (0x100, 0x200):
            return b""
        return None  # the microphone's volume, among others

    def iso(self, body):
        endpoint, _, length = struct.unpack("<BBH", body[:4])
        data = body[4:]
        if endpoint != OUT or len(data) != length or length % 8 or length > 56:
            raise ValueError(f"isochronous packet of {length} bytes to {endpoint:#x}")
        if self.rate != 48000 or not self.alternates[1]:
            raise ValueError(f"playing at {self.rate} Hz in setting {self.alternates[1]}")
        self.played[-1] += data
        self.packets[-1].append(length // 8)
        self.owed += 1
        self.pace(1)

    def pace(self, microframes):
        for _ in range(microframes):
            if IN in self.streaming:
                samples = [mic(self.spoken + i) for i in range(MIC_FRAMES)]
                self.spoken += MIC_FRAMES
                packet = b"".join(b"\x5a" + struct.pack("<h", s) for s in samples)
                self.send(ISO, struct.pack("<BBH", IN, SUCCESS, len(packet)) + packet)
        if FEEDBACK in self.streaming and self.owed >= 8:
            self.owed -= 8
            self.send(ISO, struct.pack("<BBH", FEEDBACK, SUCCESS, 4) + FEEDBACK_VALUE)

    def tick(self):
        told = time.monotonic()
        while not self.failure:
            time.sleep(0.005)
            with self.lock:
                now = time.monotonic()
                if not self.connected or IN not in self.streaming or self.alternates[1]:
                    told = now
                    continue
                microframes = int((now - told) * 8000)
                told += microframes / 8000
                self.pace(microframes)

    def start_iso(self, ident, endpoint):
        self.send(ISO_STATUS, bytes([SUCCESS, endpoint]), ident)
        self.streaming.add(endpoint)
        # QEMU hands packets to the guest once it holds 60 ms of them.
        if endpoint == IN:
            self.pace(520)
        elif endpoint == FEEDBACK:
            for _ in range(70):
                self.send(ISO, struct.pack("<BBH", FEEDBACK, SUCCESS, 4) + FEEDBACK_VALUE)

    def message(self, kind, ident, body):
        if kind == ISO:
            self.iso(body)
        elif kind == SET_ALT:
            self.alternates[body[0]] = body[1]
            self.streaming -= {OUT, FEEDBACK} if body[0] == 1 else {IN}
            self.endpoints()
            self.send(ALT_STATUS, bytes([SUCCESS, body[0], body[1]]), ident)
        elif kind == GET_ALT:
            self.send(ALT_STATUS, bytes([SUCCESS, body[0], self.alternates[body[0]]]), ident)
        elif kind == START_ISO:
            self.start_iso(ident, body[0])
        elif kind == STOP_ISO:
            self.streaming.discard(body[0])
            self.send(ISO_STATUS, bytes([SUCCESS, body[0]]), ident)
        else:
            super().message(kind, ident, body)
