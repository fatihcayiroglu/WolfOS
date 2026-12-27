#!/usr/bin/env python3
"""A USB Bluetooth controller and the devices around it, in software.

QEMU has had no Bluetooth since version 4. This is a full-speed HCI
controller (`usbredir_device`) that reports what is on its simulated air:

* a sensor anyone may connect to and read, which also asks the host for
  everything a host may be asked;
* a keyboard, which keeps its values for an encrypted link;
* a device that breaks the protocol once connected to;
* one whose advertising is malformed and whose name holds a terminal's
  escape sequence, and enough beacons to overflow the host's list.

It checks the host too: any command that is unknown, badly sized or out of
order, and any data beyond its buffers, is a failure.
"""
import struct

from usbredir_device import Device, SPEED_FULL, SUCCESS, descriptor

START_INTERRUPT, STOP_INTERRUPT, INTERRUPT_STATUS, CANCEL = 15, 16, 17, 21
BULK, INTERRUPT = 101, 103
CANCELLED = 1
EVENTS, DATA_OUT, DATA_IN = 0x81, 0x02, 0x82
EVENT_PACKET, DATA_PACKET = 16, 64
VENDOR, PRODUCT = 0x1209, 0x5733

ADDRESS = bytes([0x31, 0x30, 0x0F, 0x57, 0x02, 0x00])
ACL_LENGTH, ACL_PACKETS = 27, 3
HANDLE = 0x0040
SENSOR, KEYBOARD, LIAR, NOISE = (bytes([n, 0x22, 0x33, 0x44, 0x55, 0xC6]) for n in range(1, 5))
BEACONS = 15
BATTERY = 87
SENSOR_NAME = "Wolf Sensor"

RESET, VERSION, FEATURES, BUFFERS, BD_ADDR = 0x0C03, 0x1001, 0x1003, 0x1005, 0x1009
EVENT_MASK, LE_EVENT_MASK, LE_BUFFERS, LE_ADDRESS = 0x0C01, 0x2001, 0x2002, 0x2005
SCAN_PARAMETERS, SCAN, CONNECT, CANCEL_CONNECT, DISCONNECT = 0x200B, 0x200C, 0x200D, 0x200E, 0x0406
LENGTHS = {RESET: 0, VERSION: 0, FEATURES: 0, BUFFERS: 0, BD_ADDR: 0, EVENT_MASK: 8, LE_EVENT_MASK: 8,
           LE_BUFFERS: 0, LE_ADDRESS: 6, SCAN_PARAMETERS: 7, SCAN: 2, CONNECT: 25, CANCEL_CONNECT: 0, DISCONNECT: 3}

DEVICE = struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, 0xE0, 1, 1, 64, VENDOR, PRODUCT, 0x100, 0, 0, 0, 1)


def configuration():
    # Interface 1 would carry voice; it has no bandwidth in setting 0.
    body = b"".join([
        descriptor(4, 0, 0, 3, 0xE0, 1, 1, 0),
        descriptor(5, EVENTS, 3, EVENT_PACKET, 0, 1),
        descriptor(5, DATA_OUT, 2, DATA_PACKET, 0, 0), descriptor(5, DATA_IN, 2, DATA_PACKET, 0, 0),
        descriptor(4, 1, 0, 0, 0xE0, 1, 1, 0),
    ])
    return struct.pack("<BBHBBBBB", 9, 2, 9 + len(body), 2, 1, 0, 0xC0, 50) + body


def field(kind, value):
    return bytes([len(value) + 1, kind]) + value


def report(kind, address, data, rssi=-52):
    return struct.pack("<BB6sB", kind, 1, address, len(data)) + data + struct.pack("<b", rssi)


FLAGS = field(1, b"\x06")
# Events as they are sent: each a list of advertising reports.
AIR = [
    [report(0, SENSOR, FLAGS + field(3, struct.pack("<H", 0x180F)), -40)],
    [report(4, SENSOR, field(9, SENSOR_NAME.encode()), -40)],
    # Two devices in one event, which takes six USB packets.
    [report(0, KEYBOARD, FLAGS + field(2, struct.pack("<H", 0x1812)) + field(9, b"Wolf Keyboard")),
     report(0, LIAR, FLAGS + field(9, b"Wolf Liar"), -70)],
    # A name with an escape sequence, then a field longer than what follows.
    [report(0, NOISE, field(9, b"\x1b[2J\r\nWOLFOS_SPOOF") + b"\x1f\x09abc", 127)],
] + [[report(3, bytes([n, 0, 0, 0, 0, 0xC1]), FLAGS)] for n in range(BEACONS)]
DEVICES = 4 + BEACONS


def att_error(request, handle, why):
    return struct.pack("<BBHB", 1, request, handle, why)


class Peer:
    """A connected device: ATT requests in, L2CAP messages out."""

    services = [(1, 5, 0x1800), (6, 9, 0x180F)]
    readable = {0x2A00: (3, SENSOR_NAME.encode()), 0x2A19: (8, bytes([BATTERY]))}

    def greet(self):
        """What it sends unasked, once connected, with the answers owed."""
        return [
            (5, bytes([0x12, 7, 8, 0]) + struct.pack("<4H", 6, 6, 0, 100), bytes([0x13, 7, 2, 0, 1, 0])),
            (6, bytes([0x0B, 1]), bytes([5, 5])),
            (4, struct.pack("<BH", 2, 185), struct.pack("<BH", 3, 128)),
            (4, b"\x1b\x08\x00\x10", None),
            (4, b"\x1d\x08\x00\x10", b"\x1e"),
        ]

    def ask(self, request):
        kind = request[0]
        if kind == 2:
            return struct.pack("<BH", 3, 185)
        if kind == 0x10 and len(request) == 7:
            start, end, group = struct.unpack("<HHH", request[1:])
            if group != 0x2800 or end != 0xFFFF:
                raise ValueError(f"services asked for with {request.hex()}")
            # One each time, so the list takes several questions.
            for service in self.services:
                if service[0] >= start:
                    return b"\x11\x06" + struct.pack("<HHH", *service)
            return att_error(kind, start, 0x0A)
        if kind == 8 and len(request) == 7:
            return self.value(struct.unpack("<H", request[5:])[0])
        raise ValueError(f"ATT request {request.hex()}")

    def value(self, uuid):
        if uuid not in self.readable:
            return att_error(8, 1, 0x0A)
        handle, value = self.readable[uuid]
        return bytes([9, 2 + len(value)]) + struct.pack("<H", handle) + value


class Keyboard(Peer):
    services = [(1, 5, 0x1800), (6, 9, 0x180F), (10, 40, 0x1812)]

    def greet(self):
        return []

    def value(self, uuid):
        return att_error(8, 12, 0x0F)  # insufficient encryption


class Liar(Peer):
    # The second service begins before the first one ends.
    def greet(self):
        return []

    def ask(self, request):
        if request[0] == 0x10:
            return b"\x11\x06" + struct.pack("<6H", 1, 9, 0x1800, 6, 12, 0x180F)
        return super().ask(request)


PEERS = {SENSOR: Peer, KEYBOARD: Keyboard, LIAR: Liar}


class Controller(Device):
    NAME = b"WolfOS Bluetooth controller"
    SPEED = SPEED_FULL
    CLASS = (0xE0, 1, 1)
    IDENTITY = (VENDOR, PRODUCT, 0x100)
    INTERFACES = ((0, 0xE0, 1, 1), (1, 0xE0, 1, 1))

    def __init__(self, listener):
        # One list per plugging in: every command, and every ATT request.
        self.commands, self.asked = [], []
        super().__init__(listener)

    def plugged(self):
        self.commands.append([])
        self.asked.append([])

    def reset(self):
        self.listening = False
        self.events = []  # until the guest first polls for them
        self.waiting = []  # the guest's reads of the data endpoint
        self.outbox = []  # data packets for them
        self.scanning = False
        self.connecting = self.peer = None
        self.owed = []  # answers the peer waits for

    def endpoint_map(self):
        return {EVENTS: (3, 1, 0, EVENT_PACKET), DATA_OUT: (2, 0, 0, DATA_PACKET), DATA_IN: (2, 0, 0, DATA_PACKET)}

    def answer(self, kind, request, value, index, length, data):
        if (kind, request) == (0x80, 6):
            return {1: DEVICE, 2: configuration()}.get(value >> 8)
        if (kind, request, value, index) == (0x20, 0, 0, 0):
            self.command_bytes = data
            return b""
        return None

    def control(self, ident, body):
        self.command_bytes = None
        super().control(ident, body)
        if self.command_bytes is not None:
            self.command(self.command_bytes)

    # HCI towards the host

    def event(self, code, body):
        whole = bytes([code, len(body)]) + body
        for at in range(0, len(whole), EVENT_PACKET):
            self.events.append(whole[at:at + EVENT_PACKET])
        self.report()

    def report(self):
        while self.listening and self.events:
            piece = self.events.pop(0)
            self.send(INTERRUPT, struct.pack("<BBH", EVENTS, SUCCESS, len(piece)) + piece)

    def complete(self, opcode, body=b"\0"):
        self.event(0x0E, struct.pack("<BH", 1, opcode) + body)

    def status(self, opcode, code=0):
        self.event(0x0F, struct.pack("<BBH", code, 1, opcode))

    def say(self, channel, message):
        """An L2CAP message from the peer, in the fragments LE allows."""
        whole = struct.pack("<HH", len(message), channel) + message
        for at in range(0, len(whole), ACL_LENGTH):
            piece = whole[at:at + ACL_LENGTH]
            self.outbox.append(struct.pack("<HH", HANDLE | (0x1000 if at else 0x2000), len(piece)) + piece)
        self.deliver()

    def deliver(self):
        while self.waiting and self.outbox:
            self.bulk_status(self.waiting.pop(0), DATA_IN, SUCCESS, self.outbox.pop(0))

    def bulk_status(self, ident, endpoint, status, data=b"", length=None):
        length = len(data) if length is None else length
        self.send(BULK, struct.pack("<BBHIH", endpoint, status, length, 0, 0) + data, ident)

    # HCI from the host

    def command(self, packet):
        opcode, length = struct.unpack("<HB", packet[:3])
        body = packet[3:]
        if len(body) != length or LENGTHS.get(opcode) != length:
            raise ValueError(f"command {packet.hex()}")
        log = self.commands[-1]
        if not log and opcode != RESET:
            raise ValueError(f"the first command is {opcode:#06x}, not a reset")
        log.append((opcode, bytes(body)))
        if opcode == VERSION:
            self.complete(opcode, struct.pack("<BBHBHH", 0, 12, 1, 12, 0xFFFF, 1))
        elif opcode == FEATURES:
            self.complete(opcode, bytes([0, 0, 0, 0, 0, 0x60, 0, 0, 0]))
        elif opcode == BD_ADDR:
            self.complete(opcode, b"\0" + ADDRESS)
        elif opcode == BUFFERS:
            self.complete(opcode, struct.pack("<BHBHH", 0, 1021, 64, 8, 0))
        elif opcode == LE_BUFFERS:
            self.complete(opcode, struct.pack("<BHB", 0, ACL_LENGTH, ACL_PACKETS))
        elif opcode == SCAN:
            on = body[0] == 1
            if on == self.scanning or self.connecting or self.peer:
                raise ValueError("a scan at the wrong time")
            self.scanning = on
            self.complete(opcode)
            for reports in AIR if on else []:
                self.event(0x3E, bytes([2, len(reports)]) + b"".join(reports))
        elif opcode == CONNECT:
            if self.scanning or self.connecting or self.peer or body[4:6] != b"\0\1" or body[12] != 1:
                raise ValueError(f"connecting with {body.hex()}")
            self.status(opcode)
            self.connecting = body[6:12]
            if self.connecting in PEERS:
                self.connected_to(0)
        elif opcode == CANCEL_CONNECT:
            self.complete(opcode, b"\0" if self.connecting else b"\x0c")
            if self.connecting:
                self.connected_to(2)
        elif opcode == DISCONNECT:
            if not self.peer or body != struct.pack("<HB", HANDLE, 0x13):
                raise ValueError(f"disconnecting with {body.hex()}")
            if self.owed:
                raise ValueError(f"left owing {self.owed}")
            self.status(opcode)
            self.peer, self.outbox = None, []
            self.event(0x05, struct.pack("<BHB", 0, HANDLE, 0x16))
        else:
            self.complete(opcode)

    def connected_to(self, status):
        address, self.connecting = self.connecting, None
        self.event(0x3E, struct.pack("<BBHBB6sHHHB", 1, status, HANDLE, 0, 1, address, 24, 0, 400, 0))
        if status:
            return
        self.peer = PEERS[address]()
        for channel, message, answer in self.peer.greet():
            if answer is not None:
                self.owed.append((channel, answer))
            self.say(channel, message)

    def data(self, packet):
        handle, length, size, channel = struct.unpack("<HHHH", packet[:8])
        message = packet[8:]
        if not self.peer or handle != HANDLE or length != size + 4 or size != len(message) or length > ACL_LENGTH:
            raise ValueError(f"data {packet.hex()}")
        self.event(0x13, struct.pack("<BHH", 1, HANDLE, 1))
        if (channel, message) in self.owed:
            self.owed.remove((channel, message))
        elif channel == 4:
            self.asked[-1].append(message)
            self.say(4, self.peer.ask(message))
        else:
            raise ValueError(f"unasked for on channel {channel}: {message.hex()}")

    def message(self, kind, ident, body):
        if kind == START_INTERRUPT:
            self.listening = True
            self.send(INTERRUPT_STATUS, bytes([SUCCESS, body[0]]), ident)
            self.report()
        elif kind == STOP_INTERRUPT:
            self.listening = False
            self.send(INTERRUPT_STATUS, bytes([SUCCESS, body[0]]), ident)
        elif kind == CANCEL:
            if ident in self.waiting:
                self.waiting.remove(ident)
                self.bulk_status(ident, DATA_IN, CANCELLED)
        elif kind == BULK:
            endpoint, _, length, _, high = struct.unpack("<BBHIH", body[:10])
            if endpoint == DATA_IN:
                self.waiting.append(ident)
                self.deliver()
            elif endpoint == DATA_OUT and not high and length == len(body) - 10:
                self.bulk_status(ident, DATA_OUT, SUCCESS, length=length)
                self.data(body[10:])
            else:
                raise ValueError(f"bulk packet {body[:10].hex()}")
        else:
            super().message(kind, ident, body)
