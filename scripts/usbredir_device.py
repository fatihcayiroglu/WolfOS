#!/usr/bin/env python3
"""A USB device, in software, that QEMU plugs into a guest.

It speaks the usbredir protocol (version 0.7, as QEMU's `usb-redir` does)
over a socket. A subclass is one device: its descriptors, its endpoints and
what it does with each message.
"""
import socket
import struct
import threading

HELLO, DEVICE_CONNECT, DEVICE_DISCONNECT, RESET, INTERFACE_INFO, EP_INFO = range(6)
SET_CONFIGURATION, GET_CONFIGURATION, CONFIGURATION_STATUS = 6, 7, 8
DISCONNECT_ACK = 24
CONTROL = 100
CAP_CONNECT_VERSION, CAP_DISCONNECT_ACK, CAP_EP_SIZE, CAP_IDS64, CAP_BULK32 = 1, 3, 4, 5, 6
SUCCESS, STALL = 0, 4
SPEED_FULL, SPEED_HIGH = 1, 2


def descriptor(kind, *body):
    return bytes([len(body) + 2, kind, *body])


class Device(threading.Thread):
    """Serves one QEMU chardev connection until it closes."""

    NAME = b""
    SPEED = SPEED_HIGH
    # Class, subclass and protocol; the USB identity and release.
    CLASS = (0, 0, 0)
    IDENTITY = (0, 0, 0)
    # Each interface's number, class, subclass and protocol.
    INTERFACES = ()

    def __init__(self, listener: socket.socket):
        super().__init__(daemon=True)
        self.listener = listener
        self.lock = threading.Lock()
        self.stream = None
        self.connected = False
        # What QEMU sent to the device that left comes before its answer to
        # the disconnection, and must not reach the next one.
        self.gone = threading.Event()
        self.gone.set()
        self.failure = None
        self.reset()

    def reset(self):
        """Forget all but what the host checks: a device just powered."""

    def plugged(self):
        """It is about to be plugged in."""

    def endpoint_map(self):
        """Address to (type, interval, interface, packet size), without
        endpoint 0."""
        return {}

    def answer(self, kind, request, value, index, length, data):
        """The data of an IN request, b"" for an OUT one, None to stall."""

    def message(self, kind, ident, body):
        if kind == CONTROL:
            self.control(ident, body)
        elif kind == SET_CONFIGURATION:
            self.send(CONFIGURATION_STATUS, bytes([SUCCESS, body[0]]), ident)
        elif kind == GET_CONFIGURATION:
            self.send(CONFIGURATION_STATUS, bytes([SUCCESS, 1]), ident)
        elif kind != RESET:
            raise ValueError(f"unexpected usbredir message {kind}")

    def send(self, kind, body=b"", ident=0):
        self.stream.sendall(struct.pack("<IIQ" if self.ids64 else "<III", kind, len(body), ident) + body)

    def read(self, count):
        data = b""
        while len(data) < count:
            part = self.stream.recv(count - len(data))
            if not part:
                raise EOFError
            data += part
        return data

    def plug(self):
        if not self.gone.wait(10):
            raise TimeoutError("QEMU never confirmed the unplugging")
        with self.lock:
            self.reset()
            self.plugged()
            columns = [bytes(column).ljust(32, b"\0") for column in zip(*self.INTERFACES)]
            self.send(INTERFACE_INFO, struct.pack("<I", len(self.INTERFACES)) + b"".join(columns))
            self.endpoints()
            self.send(DEVICE_CONNECT, struct.pack("<BBBBHHH", self.SPEED, *self.CLASS, *self.IDENTITY))
            self.connected = True

    def endpoints(self):
        kind, interval, owner, size = [255] * 32, [0] * 32, [0] * 32, [0] * 32
        for address, values in {0x00: (0, 0, 0, 64), 0x80: (0, 0, 0, 64), **self.endpoint_map()}.items():
            at = (address & 0x80) >> 3 | address & 0xF
            kind[at], interval[at], owner[at], size[at] = values
        self.send(EP_INFO, bytes(kind + interval + owner) + struct.pack("<32H", *size))

    def unplug(self):
        with self.lock:
            self.connected = False
            self.gone.clear()
            self.send(DEVICE_DISCONNECT)

    def control(self, ident, body):
        _, request, kind, _, value, index, length = struct.unpack("<BBBBHHH", body[:10])
        data = body[10:]
        answer = self.answer(kind, request, value, index, length, data)
        status = STALL if answer is None else SUCCESS
        sent = (answer or b"")[:length] if kind & 0x80 else b""
        size = len(sent) if kind & 0x80 else (length if answer is not None else 0)
        self.send(CONTROL, struct.pack("<BBBBHHH", 0x80 if kind & 0x80 else 0, request, kind, status, value, index, size) + sent, ident)

    def run(self):
        try:
            self.stream, _ = self.listener.accept()
            self.stream.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1 << 20)
            self.ids64 = False
            ours = sum(1 << cap for cap in (CAP_CONNECT_VERSION, CAP_DISCONNECT_ACK, CAP_EP_SIZE, CAP_IDS64, CAP_BULK32))
            self.send(HELLO, self.NAME.ljust(64, b"\0") + struct.pack("<I", ours))
            kind, length, _ = struct.unpack("<III", self.read(12))
            hello = self.read(length)
            theirs = struct.unpack_from("<I", hello, 64)[0]
            if kind != HELLO or not all(theirs >> cap & 1 for cap in (CAP_CONNECT_VERSION, CAP_EP_SIZE, CAP_IDS64)):
                raise ValueError("QEMU speaks another usbredir")
            self.ids64 = True
            self.plug()
            while True:
                kind, length, ident = struct.unpack("<IIQ", self.read(16))
                body = self.read(length)
                if kind == DISCONNECT_ACK:
                    self.gone.set()
                    continue
                with self.lock:
                    if self.connected:
                        self.message(kind, ident, body)
        except (EOFError, ConnectionError, BrokenPipeError):
            pass
        except Exception as error:  # shown by the script that owns us
            self.failure = error
            self.stream.close()
