#!/usr/bin/env python3
"""A USB Bluetooth controller with a keyboard and a mouse in reach, for the
desktop (ADR-0484).

The controller is `usbredir_bluetooth_device`'s, but holds several links and
encrypts. The devices are HID over GATT ones by the book: they pair by LE
Secure Connections, the keyboard by a passkey typed on it, and tell nothing
over a link that is not encrypted. The curve and the codes are computed on
both sides (`pairing_functions`), so a host that got any of it wrong would
not be paired with.
"""
import os
import struct

import pairing_functions as pairing
import usbredir_bluetooth_device as base
from usbredir_bluetooth_device import (ACL_LENGTH, CANCEL_CONNECT, CONNECT, DISCONNECT, FLAGS, HANDLE, LENGTHS,
                                       SCAN, Controller, att_error, field, report)

ENCRYPT, PUBLIC_KEY, SHARE_SECRET = 0x2019, 0x2025, 0x2026
COMMANDS = {**LENGTHS, ENCRYPT: 28, PUBLIC_KEY: 0, SHARE_SECRET: 64}
PRIMARY, HID = 0x2800, 0x1812
KEYBOARD_ONLY, NO_INPUT = 2, 3

KEYBOARD_MAP = bytes([
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 1,  # Keyboard, report 1
    0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 8, 0x81, 0x02,
    0x95, 1, 0x75, 8, 0x81, 0x01,
    0x95, 6, 0x75, 8, 0x15, 0, 0x25, 0x65, 0x19, 0, 0x29, 0x65, 0x81, 0x00, 0xc0,
    0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x85, 2,  # Consumer Control, report 2
    0x15, 0, 0x26, 0xff, 0x03, 0x19, 0, 0x2a, 0xff, 0x03, 0x75, 16, 0x95, 1, 0x81, 0x00, 0xc0,
])
# 12-bit movements, as wireless mice have them.
MOUSE_MAP = bytes([
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 3, 0x09, 0x01, 0xa1, 0x00,
    0x05, 0x09, 0x19, 1, 0x29, 5, 0x15, 0, 0x25, 1, 0x95, 5, 0x75, 1, 0x81, 0x02, 0x95, 1, 0x75, 3, 0x81, 0x03,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x16, 0x01, 0xf8, 0x26, 0xff, 0x07, 0x75, 12, 0x95, 2, 0x81, 0x06,
    0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 8, 0x95, 1, 0x81, 0x06, 0xc0, 0xc0,
])


class Input:
    """A keyboard or mouse. It stays the same one however often it goes and
    comes back: its keys, its bonds."""

    def __init__(self, last, name, io, map_, ids):
        self.address = bytes([last, 0x22, 0x33, 0x44, 0x55, 0xC6])
        self.name, self.io, self.map, self.ids = name, io, map_, ids
        self.near = False
        self.private = int.from_bytes(os.urandom(31), "big") + 1
        self.key = pairing.packed(pairing.multiply(self.private))
        self.bonds = {}  # the host's address to the key
        self.typed = None  # the passkey, when somebody types it
        self.pairings = self.reconnections = 0
        # Handles: the service, its map, each report's four, its information.
        self.reports = {ident: 14 + 4 * at for at, ident in enumerate(ids)}
        self.connected(None)

    def connected(self, host):
        self.host, self.encrypted = host, False
        self.on = set()
        self.request = self.their_key = None
        self.round = 0

    def advertised(self):
        return report(0, self.address, FLAGS + field(3, struct.pack("<H", HID)) + field(9, self.name.encode()))

    # Pairing (volume 3 part H, 3.5)

    def z(self):
        return 0x80 | self.typed >> self.round & 1 if self.io != NO_INPUT else 0

    def promise(self):
        self.number = os.urandom(16)
        return b"\x03" + pairing.f4(self.key[:32], self.their_key[:32], self.number, self.z())

    def pair(self, message):
        kind, body = message[0], message[1:]
        if kind == 1:
            # What a host here must ask for: a display, bonding, a passkey
            # where it can be, Secure Connections and the longest keys.
            if body[0] not in (1, 4) or body[2] & 0x0D != 0x0D or body[3] != 16:
                raise ValueError(f"pairing asked for with {body.hex()}")
            self.request = body[:3]
            self.answered = bytes([self.io, 0, 0x0D])
            return [b"\x02" + self.answered + bytes([16, 0, 0])]
        if kind == 0x0C:
            if body == self.key:
                raise ValueError("its own public key came back")
            self.their_key = body
            self.shared = pairing.secret(self.private, body)
            return [b"\x0c" + self.key] + ([self.promise()] if self.io == NO_INPUT else [])
        if kind == 3:
            self.theirs = body
            # Held until somebody typed the passkey.
            return self.answer_promise()
        if kind == 4:
            if self.io != NO_INPUT:
                if pairing.f4(self.their_key[:32], self.key[:32], body, self.z()) != self.theirs:
                    self.request = None
                    return [b"\x05\x04"]
                self.round += 1
            self.their_number = body
            return [b"\x04" + self.number]
        if kind == 0x0D:
            if self.io != NO_INPUT and self.round != 20:
                raise ValueError(f"a check after {self.round} rounds")
            a, b = self.host + b"\1", self.address + b"\1"
            check, key = pairing.f5(self.shared, self.their_number, self.number, a, b)
            r = (self.typed or 0).to_bytes(16, "little")
            if body != pairing.f6(check, self.their_number, self.number, r, self.request, a, b):
                raise ValueError("the host's check is wrong")
            self.bonds[self.host] = key
            self.pairings += 1
            return [b"\x0d" + pairing.f6(check, self.number, self.their_number, r, self.answered, b, a)]
        if kind == 5:
            self.request = None
            return []
        raise ValueError(f"pairing message {message.hex()}")

    def answer_promise(self):
        if self.io != NO_INPUT and self.typed is None:
            self.waits = True
            return []
        self.waits = False
        return [self.promise()]

    # The service (HID over GATT)

    def value(self, handle):
        if handle == 12:
            return self.map
        for ident, first in self.reports.items():
            if handle == first + 2:
                return bytes([ident, 1])
        return None

    def ask(self, request):
        kind = request[0]
        if kind == 2:
            return struct.pack("<BH", 3, 185)
        if kind == 0x10:
            start = struct.unpack_from("<H", request, 1)[0]
            for service in ((1, 5, 0x1800), (10, 0xFFFF, HID)):
                if service[0] >= start:
                    return b"\x11\x06" + struct.pack("<HHH", *service)
            return att_error(kind, start, 0x0A)
        if kind == 8:
            start, _, uuid = struct.unpack("<HHH", request[1:])
            # The map, then each report: readable, and it can notify.
            entries = [(11, 2, 12, 0x2A4B)] + [(at - 1, 0x12, at, 0x2A4D) for at in self.reports.values()]
            entries = [entry for entry in entries if uuid == 0x2803 and entry[0] >= start][:2]
            if not entries:
                return att_error(kind, start, 0x0A)
            return b"\x09\x07" + b"".join(struct.pack("<HBHH", *entry) for entry in entries)
        if kind == 4:
            start, end = struct.unpack("<HH", request[1:])
            for first in self.reports.values():
                if start <= first + 1 and first + 2 <= end:
                    return b"\x05\x01" + struct.pack("<HHHH", first + 1, 0x2902, first + 2, 0x2908)
            return att_error(kind, start, 0x0A)
        handle = struct.unpack_from("<H", request, 1)[0]
        if not self.encrypted:
            raise ValueError(f"asked {request.hex()} over an open link")
        if kind in (10, 12):
            value, offset = self.value(handle), struct.unpack("<H", request[3:])[0] if kind == 12 else 0
            if value is None:
                raise ValueError(f"read of handle {handle}")
            # An MTU of 128 as the host has it.
            return bytes([kind + 1]) + value[offset:offset + 127]
        if kind == 0x12 and request[3:] == b"\1\0":
            self.on.add(next(ident for ident, first in self.reports.items() if first + 1 == handle))
            return b"\x13"
        raise ValueError(f"ATT request {request.hex()}")


class Radio(Controller):
    NAME = b"WolfOS Bluetooth controller"

    def __init__(self, listener):
        self.keyboard = Input(1, "Wolf Keys", KEYBOARD_ONLY, KEYBOARD_MAP, (1, 2))
        self.mouse = Input(2, "Wolf Mouse", NO_INPUT, MOUSE_MAP, (3,))
        self.inputs = (self.keyboard, self.mouse)
        self.links = {}
        self.own = os.urandom(31)
        super().__init__(listener)

    def reset(self):
        super().reset()
        for device in self.inputs:
            device.connected(None)
        self.links, self.parts, self.random, self.hosts = {}, {}, None, set()

    # What a person does

    def bring(self, device):
        """Near and awake, so that it advertises."""
        with self.lock:
            device.near = True
            self.meet(device)

    def meet(self, device):
        if self.scanning and device.near and device not in self.links.values():
            self.event(0x3E, b"\x02\x01" + device.advertised())
        if self.connecting == device.address and device.near:
            self.linked(device)

    def take_away(self, device):
        with self.lock:
            device.near = False
            for handle, there in list(self.links.items()):
                if there is device:
                    self.unlinked(handle, 0x08)

    def type_passkey(self, passkey):
        with self.lock:
            self.keyboard.typed = passkey
            if self.keyboard.waits:
                self.answers(self.keyboard, self.keyboard.answer_promise())

    def tell(self, device, ident, body):
        """One report, if the host listens for it over an encrypted link."""
        with self.lock:
            if not device.encrypted or ident not in device.on:
                raise ValueError(f"{device.name} has nobody to tell")
            self.speak(device, 4, b"\x1b" + struct.pack("<H", device.reports[ident]) + body)

    def keys(self, *usages, modifiers=0):
        self.tell(self.keyboard, 1, bytes([modifiers, 0, *usages]).ljust(8, b"\0"))

    def move(self, dx=0, dy=0, buttons=0, wheel=0):
        packed = (dx & 0xFFF | (dy & 0xFFF) << 12).to_bytes(3, "little")
        self.tell(self.mouse, 3, bytes([buttons]) + packed + struct.pack("<b", wheel))

    # The controller

    def handle(self, device):
        return next(handle for handle, there in self.links.items() if there is device)

    def speak(self, device, channel, message):
        handle, whole = self.handle(device), struct.pack("<HH", len(message), channel) + message
        for at in range(0, len(whole), ACL_LENGTH):
            piece = whole[at:at + ACL_LENGTH]
            self.outbox.append(struct.pack("<HH", handle | (0x1000 if at else 0x2000), len(piece)) + piece)
        self.deliver()

    def answers(self, device, messages):
        for message in messages:
            self.speak(device, 6, message)

    def linked(self, device):
        self.connecting = None
        handle = next(handle for handle in range(HANDLE, HANDLE + 9) if handle not in self.links)
        self.links[handle] = device
        device.connected(self.random if self.from_random else base.ADDRESS)
        device.waits, device.typed = False, None
        self.hosts.add(device.host)
        self.event(0x3E, struct.pack("<BBHBB6sHHHB", 1, 0, handle, 0, 1, device.address, 24, 0, 400, 0))

    def unlinked(self, handle, why):
        device = self.links.pop(handle)
        device.connected(None)
        self.parts.pop(handle, None)
        self.outbox = [piece for piece in self.outbox if struct.unpack_from("<H", piece)[0] & 0xFFF != handle]
        self.event(0x05, struct.pack("<BHB", 0, handle, why))

    def command(self, packet):
        opcode, length = struct.unpack("<HB", packet[:3])
        body = packet[3:]
        if opcode not in (SCAN, CONNECT, CANCEL_CONNECT, DISCONNECT, ENCRYPT, PUBLIC_KEY, SHARE_SECRET):
            super().command(packet)
            if opcode == base.LE_ADDRESS:
                if self.scanning or self.connecting:
                    raise ValueError("its address was changed at the wrong time")
                self.random = body
            return
        if len(body) != length or COMMANDS[opcode] != length:
            raise ValueError(f"command {packet.hex()}")
        self.commands[-1].append((opcode, bytes(body)))
        if opcode == SCAN:
            on = body[0] == 1
            if on == self.scanning or self.connecting:
                raise ValueError("a scan at the wrong time")
            self.scanning = on
            self.complete(opcode)
            for device in self.inputs if on else ():
                self.meet(device)
        elif opcode == CONNECT:
            if self.scanning or self.connecting or body[4:6] != b"\0\1":
                raise ValueError(f"connecting with {body.hex()}")
            self.status(opcode)
            self.connecting, self.from_random = body[6:12], body[12] == 1
            for device in self.inputs:
                self.meet(device)
        elif opcode == CANCEL_CONNECT:
            self.complete(opcode, b"\0" if self.connecting else b"\x0c")
            if self.connecting:
                address, self.connecting = self.connecting, None
                self.event(0x3E, struct.pack("<BBHBB6sHHHB", 1, 2, 0, 0, 1, address, 0, 0, 0, 0))
        elif opcode == DISCONNECT:
            handle = struct.unpack("<HB", body)[0]
            if handle in self.links:
                self.status(opcode)
                self.unlinked(handle, 0x16)
            else:
                self.status(opcode, 2)
        elif opcode == PUBLIC_KEY:
            self.status(opcode)
            self.private = int.from_bytes(os.urandom(31), "big") + 1
            self.event(0x3E, b"\x08\0" + pairing.packed(pairing.multiply(self.private)))
        elif opcode == SHARE_SECRET:
            self.status(opcode)
            self.event(0x3E, b"\x09\0" + pairing.secret(self.private, body))
        else:
            handle, number, diversifier, key = struct.unpack("<HQH16s", body)
            device = self.links[handle]
            if number or diversifier:
                raise ValueError("a key of the older pairing")
            self.status(opcode)
            known = device.bonds.get(device.host)
            device.encrypted = known == key
            device.reconnections += device.encrypted and device.request is None
            self.event(8, struct.pack("<BHB", 0 if device.encrypted else 0x06, handle, device.encrypted))

    def data(self, packet):
        handle, length = struct.unpack("<HH", packet[:4])
        handle, first = handle & 0xFFF, handle & 0x3000 == 0
        if length != len(packet) - 4 or length > ACL_LENGTH:
            raise ValueError(f"data {packet.hex()}")
        self.event(0x13, struct.pack("<BHH", 1, handle, 1))
        device = self.links.get(handle)
        if device is None:
            return  # it left while this was on its way
        if first == bool(self.parts.get(handle)):
            raise ValueError("fragments out of order")
        whole = self.parts.get(handle, b"") + packet[4:]
        size, channel = struct.unpack("<HH", whole[:4])
        if len(whole) < size + 4:
            self.parts[handle] = whole
            return
        self.parts[handle] = b""
        message = whole[4:]
        if len(message) != size:
            raise ValueError("a fragment too long")
        if channel == 6:
            self.answers(device, device.pair(message))
        elif channel == 4:
            self.asked[-1].append(message)
            self.speak(device, 4, device.ask(message))
        else:
            raise ValueError(f"channel {channel}: {message.hex()}")
