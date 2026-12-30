#!/usr/bin/env python3
"""A network over USB, in software, that QEMU plugs into a guest: a telephone
that shares its connection by RNDIS as Android does, or an adapter that speaks
CDC NCM behind a configuration only its maker knows.

QEMU's own `usb-net` speaks ECM and has its RNDIS in a second configuration
nobody chooses who knows ECM. These two (`usbredir_device`) are high-speed
devices. Their frames come from and go to a UDP socket, one in each datagram, to
which QEMU's `-netdev dgram` connects its own network.

They do what is allowed and seldom: several frames in a transfer, a late answer,
an old one before it, a question of their own, broken blocks between good ones.
"""
import collections
import socket
import struct
import threading

from usbredir_audio_device import ALT_STATUS, GET_ALT, SET_ALT
from usbredir_bluetooth_device import BULK, CANCEL, CANCELLED, INTERRUPT, INTERRUPT_STATUS, START_INTERRUPT, STOP_INTERRUPT
from usbredir_device import CONFIGURATION_STATUS, GET_CONFIGURATION, SET_CONFIGURATION, SUCCESS, Device, descriptor

VENDOR, PRODUCT = 0x1209, 0x5735
NOTICES, DATA_IN, DATA_OUT = 0x81, 0x82, 0x03
ADDRESS = bytes.fromhex("525400c0ffee")
FRAME = 1514
# A place 2 behind a multiple of 4, so that what is in the frame is aligned.
DIVISOR, REMAINDER = 4, 2


def interface(number, alternate, endpoints, *kind):
    return descriptor(4, number, alternate, endpoints, *kind, 0)


def endpoint(address, kind, size):
    return descriptor(5, address, kind, size & 0xFF, size >> 8, 9 if kind == 3 else 0)


def configuration(value, interfaces, *parts):
    body = b"".join(parts)
    return struct.pack("<BBHBBBBB", 9, 2, len(body) + 9, interfaces, value, 0, 0x80, 50) + body


BULKS = endpoint(DATA_IN, 2, 512) + endpoint(DATA_OUT, 2, 512)


class Network(Device):
    """What the two have in common."""

    IDENTITY = (VENDOR, PRODUCT, 0x100)
    CONFIGURATIONS = ()
    DATA = 1
    # The setting of the data interface that has endpoints.
    SETTING = 0

    def __init__(self, listener, wire: socket.socket, other: tuple[str, int]):
        self.wire, self.other = wire, other
        # What the guest sent and what was sent to it, frames.
        self.heard, self.said, self.batches = 0, 0, 0
        super().__init__(listener)
        threading.Thread(target=self.pull, daemon=True).start()

    def reset(self):
        self.setting, self.chosen, self.listening = 0, 0, False
        self.waiting, self.transfers, self.frames = [], collections.deque(), collections.deque()
        self.cable = True

    def endpoint_map(self):
        endpoints = {NOTICES: (3, 9, 0, 16)}
        if self.setting == self.SETTING:
            endpoints |= {DATA_IN: (2, 0, self.DATA, 512), DATA_OUT: (2, 0, self.DATA, 512)}
        return endpoints

    def descriptor(self, kind, index):
        if kind == 1:
            return struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, *self.CLASS, 64, *self.IDENTITY, 0, 1, 0, len(self.CONFIGURATIONS))
        if kind == 2 and index < len(self.CONFIGURATIONS):
            return self.CONFIGURATIONS[index]
        text = {1: self.NAME.decode(), 2: ADDRESS.hex().upper()}.get(index)
        if kind == 3 and text:
            return bytes([2 + 2 * len(text), 3]) + text.encode("utf-16le")
        return None

    def answer(self, kind, request, value, index, length, data):
        if (kind, request) == (0x80, 6):
            return self.descriptor(value >> 8, value & 0xFF)
        return self.asked(kind, request, value, index, length, data)

    def asked(self, kind, request, value, index, length, data):
        return None

    def pull(self):
        """What comes from the wire goes to the guest."""
        while True:
            try:
                self.wire.settimeout(None)
                frames = [self.wire.recv(2048)]
                # Another often comes close behind.
                self.wire.settimeout(0.002)
                try:
                    frames.append(self.wire.recv(2048))
                except TimeoutError:
                    pass
            except OSError:
                return
            with self.lock:
                if self.connected and self.cable and self.setting == self.SETTING and len(self.frames) < 200:
                    self.frames += frames
                    try:
                        self.deliver()
                    except OSError:
                        return  # QEMU ended

    def notice(self, body):
        if self.listening:
            self.send(INTERRUPT, struct.pack("<BBH", NOTICES, SUCCESS, len(body)) + body)

    def deliver(self):
        while self.waiting and (self.transfers or self.frames):
            if not self.transfers:
                self.gather()
            self.bulk(self.waiting.pop(0), DATA_IN, SUCCESS, self.transfers.popleft())

    def gather(self):
        """Up to two frames that wait become a transfer."""
        frames = [self.frames.popleft() for _ in range(min(2, len(self.frames)))]
        self.said += len(frames)
        self.batches += len(frames) > 1
        self.transfers.append(self.pack(frames))

    def bulk(self, ident, address, status, data=b"", length=None):
        length = len(data) if length is None else length
        self.send(BULK, struct.pack("<BBHIH", address, status, length & 0xFFFF, 0, length >> 16) + data, ident)

    def message(self, kind, ident, body):
        if kind == SET_CONFIGURATION:
            self.chosen, self.setting = body[0], 0
            self.endpoints()
            self.send(CONFIGURATION_STATUS, bytes([SUCCESS, body[0]]), ident)
        elif kind == GET_CONFIGURATION:
            self.send(CONFIGURATION_STATUS, bytes([SUCCESS, self.chosen]), ident)
        elif kind == SET_ALT:
            number, setting = body[0], body[1]
            if number == self.DATA:
                self.setting = setting
                self.endpoints()
            self.send(ALT_STATUS, bytes([SUCCESS, number, setting]), ident)
        elif kind == GET_ALT:
            self.send(ALT_STATUS, bytes([SUCCESS, body[0], self.setting if body[0] == self.DATA else 0]), ident)
        elif kind in (START_INTERRUPT, STOP_INTERRUPT):
            self.listening = kind == START_INTERRUPT
            self.send(INTERRUPT_STATUS, bytes([SUCCESS, body[0]]), ident)
            if self.listening:
                self.told()
        elif kind == CANCEL:
            if ident in self.waiting:
                self.waiting.remove(ident)
                self.bulk(ident, DATA_IN, CANCELLED)
        elif kind == BULK:
            address, _, low, _, high = struct.unpack("<BBHIH", body[:10])
            if address == DATA_IN:
                self.waiting.append(ident)
                self.deliver()
            else:
                self.bulk(ident, address, SUCCESS, length=low | high << 16)
                for frame in self.unpack(body[10:]):
                    self.heard += 1
                    if self.cable:
                        self.wire.sendto(frame, self.other)
        else:
            super().message(kind, ident, body)

    def told(self):
        """The guest listens for notices now."""


class Adapter(Network):
    """CDC NCM, in its second configuration."""

    NAME = b"WolfOS adapter"
    CLASS = (0, 0, 0)
    INTERFACES = ((0, 2, 0x0D, 0), (1, 0x0A, 0, 1))
    SETTING = 1
    CONFIGURATIONS = (
        configuration(1, 1, interface(0, 0, 3, 0xFF, 0xFF, 0), BULKS, endpoint(NOTICES, 3, 16)),
        configuration(
            2, 2, interface(0, 0, 1, 2, 0x0D, 0), bytes([5, 0x24, 0, 0x10, 1]), bytes([5, 0x24, 6, 0, 1]),
            bytes([13, 0x24, 0x0F, 2]) + struct.pack("<IHHB", 0, FRAME, 0, 0), bytes([6, 0x24, 0x1A, 0, 1, 0]), endpoint(NOTICES, 3, 16),
            interface(1, 0, 0, 0x0A, 0, 1), interface(1, 1, 2, 0x0A, 0, 1), BULKS,
        ),
    )

    def reset(self):
        super().reset()
        self.most, self.format, self.number = 16384, None, 0

    def asked(self, kind, request, value, index, length, data):
        if (kind, request) == (0xA1, 0x80):
            return struct.pack("<HHIHHHHIHHHH", 28, 3, 16384, 4, 0, 4, 0, 16384, DIVISOR, REMAINDER, 8, 0)
        if (kind, request) == (0x21, 0x84) and self.setting == 0:
            self.format = value
            return b""
        if (kind, request) == (0x21, 0x86) and self.setting == 0 and len(data) == 4:
            self.most = struct.unpack("<I", data)[0]
            return b""
        return None

    def told(self):
        self.plugged_in(self.cable)

    def plugged_in(self, cable):
        """The adapter's own cable."""
        self.cable = cable
        # A speed first, as the standard has it.
        self.notice(struct.pack("<BBHHHII", 0xA1, 0x2A, 0, 0, 8, 10**9, 10**9))
        self.notice(struct.pack("<BBHHH", 0xA1, 0, cable, 0, 0))

    def pack(self, frames):
        self.number += 1
        if self.number % 5 == 0:
            # A block that names a place behind its end comes before the good one.
            self.transfers.append(b"NCMH" + struct.pack("<HHHH", 12, 0, 40, 12) + b"NCM0" + struct.pack("<HHHHHH", 16, 0, 30, 60, 0, 0) + bytes(12))
        table = 12
        at = table + 8 + 4 * (len(frames) + 1)
        entries, data = [], b""
        for frame in frames:
            data += bytes(-(at + len(data)) % 4)
            entries.append((at + len(data), len(frame)))
            data += frame
        block = b"NCMH" + struct.pack("<HHHH", 12, self.number & 0xFFFF, at + len(data), table) + b"NCM0" + struct.pack("<HH", at - table, 0)
        block += b"".join(struct.pack("<HH", *entry) for entry in [*entries, (0, 0)]) + data
        if len(block) > self.most:
            raise ValueError(f"a block of {len(block)} bytes for a guest that takes {self.most}")
        return block

    def unpack(self, block):
        if (self.format, self.chosen) != (0, 2):
            raise ValueError(f"format {self.format} in configuration {self.chosen}")
        signature, header, _, length, table = struct.unpack_from("<4sHHHH", block)
        if (signature, header) != (b"NCMH", 12) or length != len(block) or table % 4:
            raise ValueError(f"no block of NCM's: {block[:28].hex()} of {len(block)}")
        signature, size, following, at, count = struct.unpack_from("<4sHHHH", block, table)
        if signature != b"NCM0" or size != 16 or following or block[table + 12:table + 16] != bytes(4):
            raise ValueError(f"no table of NCM's: {block[table:table + 16].hex()}")
        if at % DIVISOR != REMAINDER or at + count > len(block):
            raise ValueError(f"a frame at {at}, {count} long, in {len(block)}")
        yield block[at:at + count]


class Phone(Network):
    """RNDIS, behind the interface for its files and before its debugger's."""

    NAME = b"WolfOS telephone"
    CLASS = (0, 0, 0)
    INTERFACES = ((0, 0xE0, 1, 3), (1, 0x0A, 0, 0), (2, 0xFF, 0x42, 1))
    CONFIGURATIONS = (
        configuration(
            1, 3, bytes([8, 11, 0, 2, 0xE0, 1, 3, 0]), interface(0, 0, 1, 0xE0, 1, 3), bytes([5, 0x24, 0, 0x10, 1]),
            bytes([5, 0x24, 1, 0, 1]), bytes([4, 0x24, 2, 0]), bytes([5, 0x24, 6, 0, 1]), endpoint(NOTICES, 3, 16),
            interface(1, 0, 2, 0x0A, 0, 0), BULKS,
            interface(2, 0, 2, 0xFF, 0x42, 1), endpoint(0x04, 2, 512), endpoint(0x85, 2, 512),
        ),
    )

    def reset(self):
        super().reset()
        self.answers, self.begun, self.filter, self.kept = collections.deque(), False, 0, 0

    def speak(self, *answers):
        self.answers += answers
        self.notice(struct.pack("<II", 1, 0))

    def plugged_in(self, cable):
        """The telephone's own connection comes or goes."""
        self.cable = cable
        self.speak(struct.pack("<IIIII", 7, 20, 0x4001000B if cable else 0x4001000C, 0, 0))

    def ask(self):
        """Is anybody there?"""
        self.speak(struct.pack("<III", 8, 12, 0x1234))

    def asked(self, kind, request, value, index, length, data):
        if (kind, request, index) == (0xA1, 1, 0):
            # Not yet: a single 0, as Windows' documents have it.
            return self.answers.popleft() if self.answers else b"\0"
        if (kind, request, index) != (0x21, 0, 0):
            return None
        what, size, number = struct.unpack_from("<III", data)
        if size != len(data):
            raise ValueError(f"a message of {size} bytes in {len(data)}")
        if what == 2:
            self.begun = True
            # An answer to someone else first.
            self.speak(struct.pack("<IIII", 0x80000005, 16, 99, 0),
                       struct.pack("<13I", 0x80000002, 52, number, 0, 1, 0, 1, 0, 4, 0x4000, 2, 0, 0))
        elif what == 4 and self.begun:
            known = struct.unpack_from("<I", data, 12)[0] == 0x01010101
            self.speak(struct.pack("<6I", 0x80000004, 24 + 6 * known, number, 0 if known else 0xC00000BB, 6 * known, 16 * known) + ADDRESS * known)
        elif what == 5 and self.begun:
            if struct.unpack_from("<II", data, 12) != (0x0001010E, 4):
                raise ValueError(f"set {data.hex()}")
            self.filter = struct.unpack_from("<I", data, 28)[0]
            self.speak(struct.pack("<IIII", 0x80000005, 16, number, 0))
        elif what == 0x80000008 and number == 0x1234:
            self.kept += 1
        else:
            raise ValueError(f"message {data.hex()}")
        return b""

    def pack(self, frames):
        transfer = b""
        for frame in frames:
            size = 44 + len(frame) + 3 & ~3
            transfer += struct.pack("<11I", 1, size, 36, len(frame), 0, 0, 0, 0, 0, 0, 0) + frame.ljust(size - 44, b"\0")
        return transfer

    def unpack(self, transfer):
        what, size, at, count = struct.unpack_from("<IIII", transfer)
        if what != 1 or size % 4 or not size <= len(transfer) <= size + 1 or at + 8 + count > size or not self.filter:
            raise ValueError(f"no packet of RNDIS's: {transfer[:44].hex()} of {len(transfer)}")
        yield transfer[at + 8:at + 8 + count]
