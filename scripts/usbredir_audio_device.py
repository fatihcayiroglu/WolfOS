#!/usr/bin/env python3
"""A USB Audio Class 2 headset, in software, that QEMU plugs into a guest.

QEMU's own usb-audio is a full-speed UAC1 speaker. This device speaks the
usbredir protocol (version 0.7, as QEMU's `usb-redir` does) over a socket
and is a high-speed UAC2 headset: an asynchronous sink with a feedback
endpoint, one 24-bit microphone, a clock behind a selector, and feature
units, one of which it refuses to describe.

It has no clock of its own. The guest's playback packets, one every
microframe, pace the microphone and the feedback, so a slow host delays
both ways alike and loses nothing.
"""
import socket
import struct
import threading

HELLO, DEVICE_CONNECT, DEVICE_DISCONNECT, RESET, INTERFACE_INFO, EP_INFO = range(6)
SET_CONFIGURATION, GET_CONFIGURATION, CONFIGURATION_STATUS = 6, 7, 8
SET_ALT, GET_ALT, ALT_STATUS = 9, 10, 11
START_ISO, STOP_ISO, ISO_STATUS = 12, 13, 14
DISCONNECT_ACK = 24
CONTROL, ISO = 100, 102
CAP_CONNECT_VERSION, CAP_DISCONNECT_ACK, CAP_EP_SIZE, CAP_IDS64, CAP_BULK32 = 1, 3, 4, 5, 6
SUCCESS, STALL = 0, 4
SPEED_HIGH = 2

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


def descriptor(kind, *body):
    return bytes([len(body) + 2, kind, *body])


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


class Headset(threading.Thread):
    """Serves one QEMU chardev connection until it closes."""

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
        # What the guest did, for the host's checks.
        self.played = []  # one bytearray of S32 stereo per plugging in
        self.packets = []  # and its packets' frame counts
        self.requests = []
        self.reset()

    def reset(self):
        self.alternates = {0: 0, 1: 0, 2: 0}
        self.streaming = set()
        self.rate = 44100
        self.spoken = 0
        self.owed = 0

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
            self.played.append(bytearray())
            self.packets.append([])
            classes = [bytes([v] * 3 + [0] * 29) for v in (1,)]
            self.send(INTERFACE_INFO, struct.pack("<I", 3) + bytes([0, 1, 2] + [0] * 29) + classes[0]
                      + bytes([1, 2, 2] + [0] * 29) + bytes([0x20] * 3 + [0] * 29))
            self.endpoints()
            self.send(DEVICE_CONNECT, struct.pack("<BBBBHHH", SPEED_HIGH, 0xEF, 2, 1, VENDOR, PRODUCT, 0x100))
            self.connected = True

    def endpoints(self):
        kind, interval, owner, size = [255] * 32, [0] * 32, [0] * 32, [0] * 32
        def put(address, *values):
            at = (address & 0x80) >> 3 | address & 0xF
            kind[at], interval[at], owner[at], size[at] = values
        put(0x00, 0, 0, 0, 64)
        put(0x80, 0, 0, 0, 64)
        if self.alternates[1]:
            put(OUT, 1, 1, 1, 56)
            put(FEEDBACK, 1, 8, 1, 4)
        if self.alternates[2]:
            put(IN, 1, 1, 2, 24)
        self.send(EP_INFO, bytes(kind + interval + owner) + struct.pack("<32H", *size))

    def unplug(self):
        with self.lock:
            self.connected = False
            self.gone.clear()
            self.send(DEVICE_DISCONNECT)

    def control(self, ident, body):
        _, request, kind, _, value, index, length = struct.unpack("<BBBBHHH", body[:10])
        data = body[10:]
        self.requests.append((kind, request, value, index, bytes(data)))
        answer = self.answer(kind, request, value, index, length, data)
        status = STALL if answer is None else SUCCESS
        sent = (answer or b"")[:length] if kind & 0x80 else b""
        size = len(sent) if kind & 0x80 else (length if answer is not None else 0)
        self.send(CONTROL, struct.pack("<BBBBHHH", 0x80 if kind & 0x80 else 0, request, kind, status, value, index, size) + sent, ident)

    def answer(self, kind, request, value, index, length, data):
        """The data of an IN request, b"" for an OUT one, None to stall."""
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
        if kind == CONTROL:
            self.control(ident, body)
        elif kind == ISO:
            self.iso(body)
        elif kind == SET_CONFIGURATION:
            self.send(CONFIGURATION_STATUS, bytes([SUCCESS, body[0]]), ident)
        elif kind == GET_CONFIGURATION:
            self.send(CONFIGURATION_STATUS, bytes([SUCCESS, 1]), ident)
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
        elif kind != RESET:
            raise ValueError(f"unexpected usbredir message {kind}")

    def run(self):
        try:
            self.stream, _ = self.listener.accept()
            self.stream.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1 << 20)
            self.ids64 = False
            ours = sum(1 << cap for cap in (CAP_CONNECT_VERSION, CAP_DISCONNECT_ACK, CAP_EP_SIZE, CAP_IDS64, CAP_BULK32))
            self.send(HELLO, b"WolfOS UAC2 headset".ljust(64, b"\0") + struct.pack("<I", ours))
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
