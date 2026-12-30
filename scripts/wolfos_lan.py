"""A small network in user space for one QEMU guest (ADR-0431).

QEMU hands every Ethernet frame over a pair of Unix datagram sockets. This
side is a router that leases one address, a name server that knows one name,
and one HTTP server behind the router. It also misbehaves where a real
network does: before every real DNS answer come forged ones, and some TCP
segments are lost once.
"""
from pathlib import Path
import socket
import struct
import threading
import time

from qemu_virtio_net_smoke import GATEWAY_IP, GUEST_IP, GUEST_MAC, ones_complement

ROUTER_MAC = bytes.fromhex("52550a000202")
DNS_IP = bytes([10, 0, 2, 3])
SERVER_IP = bytes([192, 0, 2, 80])
FORGED_IP = bytes([192, 0, 2, 66])
LEASE = 86400
MSS = 1460
FIN, SYN, RST, ACK = 1, 2, 4, 16


def checksum(data: bytes) -> bytes:
    return struct.pack("!H", ~ones_complement(data) & 0xFFFF)


def ethernet(kind: int, payload: bytes, to: bytes = GUEST_MAC) -> bytes:
    return (to + ROUTER_MAC + struct.pack("!H", kind) + payload).ljust(60, b"\0")


def ipv4(source: bytes, target: bytes, protocol: int, payload: bytes, to: bytes = GUEST_MAC) -> bytes:
    header = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(payload), 0, 0x4000, 64, protocol, 0, source, target)
    return ethernet(0x0800, header[:10] + checksum(header) + header[12:] + payload, to)


def pseudo(source: bytes, target: bytes, protocol: int, length: int) -> bytes:
    return source + target + struct.pack("!BBH", 0, protocol, length)


def udp(source, target, data: bytes, to: bytes = GUEST_MAC) -> bytes:
    length = 8 + len(data)
    header = struct.pack("!HHHH", source[1], target[1], length, 0)
    total = checksum(pseudo(source[0], target[0], 17, length) + header + data)
    return ipv4(source[0], target[0], 17, header[:6] + (total if any(total) else b"\xff\xff") + data, to)


def tcp(source, target, seq: int, ack: int, flags: int, data: bytes = b"", window: int = 65535) -> bytes:
    options = struct.pack("!BBH", 2, 4, MSS) if flags & SYN else b""
    header = struct.pack("!HHIIBBHHH", source[1], target[1], seq & 0xFFFFFFFF, ack & 0xFFFFFFFF,
                         (20 + len(options)) << 2, flags, window, 0, 0) + options
    total = checksum(pseudo(source[0], target[0], 6, len(header) + len(data)) + header + data)
    return ipv4(source[0], target[0], 6, header[:16] + total + header[18:] + data)


def valid(source: bytes, target: bytes, protocol: int, segment: bytes) -> bool:
    return ones_complement(pseudo(source, target, protocol, len(segment)) + segment) == 0xFFFF


def dns_name(data: bytes, at: int = 12) -> str:
    labels = []
    while data[at]:
        labels.append(data[at + 1:at + 1 + data[at]].decode())
        at += 1 + data[at]
    return ".".join(labels)


def wants_v4(query: bytes) -> bool:
    """The guest asks for both kinds of address at once."""
    return query[-4:-2] == b"\0\1"


def dns_answer(query: bytes, address: bytes | None, identifier: bytes | None = None) -> bytes:
    """An answer to `query`: `address`, or that the name does not exist."""
    flags = 0x8180 if address else 0x8183
    header = (identifier or query[:2]) + struct.pack("!HHHHH", flags, 1, 1 if address else 0, 0, 0)
    record = b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 60, 4) + address if address else b""
    return header + query[12:] + record


class Stream:
    """The HTTP server's end of one connection: go-back-N, nothing more."""
    mss = MSS

    def __init__(self, lan, source, target, seq):
        self.lan, self.source, self.target = lan, source, target
        self.expect, self.start = seq + 1, 0x10000000
        self.una = self.next = self.start + 1
        self.window, self.moved = 0, time.monotonic()
        self.request, self.reply, self.finished = b"", b"", False
        self.send(self.start, SYN | ACK)

    def send(self, seq, flags, data=b""):
        self.lan.send(tcp(self.source, self.target, seq, self.expect, flags, data))

    def segment(self, seq, ack, flags, window, data):
        if flags & ACK:
            acked = (ack - self.una) & 0xFFFFFFFF
            if 0 < acked <= self.end() - self.una:
                self.una, self.moved = self.una + acked, time.monotonic()
                self.next = max(self.next, self.una)
            self.window = window
        if seq == self.expect & 0xFFFFFFFF:
            self.request += data
            self.expect += len(data)
            if flags & FIN:
                self.expect += 1
                self.finished = True
            if data or flags & FIN:
                self.send(self.next, ACK)
            if not self.reply and self.request.endswith(b"\r\n\r\n"):
                self.reply = b"HTTP/1.0 200 OK\r\n\r\n" + self.lan.pages.get(self.request.split()[1].decode(), b"")
        elif data or flags & (SYN | FIN):
            self.send(self.next, ACK)
        self.push()

    def end(self):
        """One past the last sequence number, the FIN's included."""
        return self.start + 1 + (len(self.reply) + 1 if self.reply else 0)

    def push(self):
        if self.next > self.una and time.monotonic() - self.moved > 0.3:
            self.next, self.moved = self.una, time.monotonic()
            self.lan.resent += 1
        while self.next < self.end():
            at = self.next - self.start - 1
            data = self.reply[at:at + self.mss]
            last = at + len(data) == len(self.reply)
            if self.next + len(data) - self.una > self.window:
                break
            self.send(self.next, ACK | (FIN if last else 0), data)
            self.next += len(data) + last

    def done(self):
        return self.finished and self.reply and self.una == self.end()


class Lan:
    def __init__(self, root: Path, page: bytes, others: dict[str, bytes] | None = None):
        self.pages, self.log, self.problems = {"/": page, **(others or {})}, [], []
        guest, own = root / "guest.sock", root / "lan.sock"
        self.netdev = ["-netdev", f"dgram,id=n0,local.type=unix,local.path={guest},remote.type=unix,remote.path={own}"]
        self.guest = str(guest)
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.sock.bind(str(own))
        self.sock.settimeout(0.05)
        self.forged = self.lost = self.resent = 0
        self.streams, self.dropped, self.names, self.leased = {}, set(), [], 0
        self.stopping = threading.Event()
        self.thread = threading.Thread(target=self.run)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        self.thread.join(timeout=10)
        self.sock.close()

    def run(self):
        while not self.stopping.is_set():
            try:
                self.frame(self.sock.recv(65536))
            except socket.timeout:
                pass
            except Exception as error:  # reported by `check`
                self.problems.append(f"{type(error).__name__}: {error}")
            for stream in list(self.streams.values()):
                stream.push()
            self.tick()

    def tick(self):
        """What else is due by now: nothing here."""

    def send(self, frame: bytes):
        try:
            self.sock.sendto(frame, self.guest)
        except (FileNotFoundError, ConnectionRefusedError):
            pass  # QEMU has gone

    def lose(self, what) -> bool:
        """Lose the segment `what` names, once."""
        if what in self.dropped:
            return False
        self.dropped.add(what)
        self.lost += 1
        return True

    def frame(self, frame: bytes):
        if frame[6:12] != GUEST_MAC:
            self.problems.append(f"a frame from {frame[6:12].hex()}")
            return
        kind, body = struct.unpack("!H", frame[12:14])[0], frame[14:]
        if kind == 0x0806:
            sender, target = body[14:18], body[24:28]
            self.log.append(f"arp {target}")
            if body[6:8] == b"\0\1" and target in (GATEWAY_IP, DNS_IP):
                self.send(ethernet(0x0806, body[:6] + b"\0\2" + ROUTER_MAC + target + GUEST_MAC + sender))
            elif body[6:8] == b"\0\1":
                self.problems.append(f"ARP for {target}, which is not on this network")
            return
        if kind == 0x86dd:
            return  # Nobody speaks IPv6 here (`wolfos_lan6.py` does).
        if kind != 0x0800 or ones_complement(body[:20]) != 0xFFFF:
            self.problems.append(f"a frame of type {kind:#x} or a bad IPv4 header")
            return
        length, protocol = struct.unpack("!H", body[2:4])[0], body[9]
        source, target, data = body[12:16], body[16:20], body[20:length]
        if protocol == 1:
            echo = b"\0\0\0\0" + data[4:]
            self.send(ipv4(target, source, 1, b"\0\0" + checksum(echo) + data[4:]))
            return
        if not valid(source, target, protocol, data):
            self.problems.append(f"a bad checksum in protocol {protocol}")
            return
        ports = struct.unpack("!HH", data[:4])
        if protocol == 17 and ports == (68, 67):
            self.dhcp(data[8:])
        elif protocol == 17 and target == DNS_IP and ports[1] == 53:
            self.dns((target, 53), (source, ports[0]), data[8:])
        elif protocol == 6 and source == GUEST_IP:
            self.tcp((target, ports[1]), (source, ports[0]), data)
        else:
            self.problems.append(f"protocol {protocol} to {target} ports {ports}")

    def dhcp(self, data: bytes):
        options, at = {}, 240
        while data[at] != 255:
            options[data[at]] = data[at + 2:at + 2 + data[at + 1]]
            at += 2 + data[at + 1]
        kind = {b"\1": 2, b"\3": 5}[options[53]]
        self.leased += kind == 5
        reply = (b"\2\1\6\0" + data[4:8] + bytes(8) + GUEST_IP + bytes(8) + GUEST_MAC).ljust(236, b"\0")
        reply += b"\x63\x82\x53\x63" + bytes([53, 1, kind, 54, 4]) + GATEWAY_IP + bytes([1, 4, 255, 255, 255, 0, 3, 4])
        reply += GATEWAY_IP + bytes([6, 4]) + DNS_IP + bytes([51, 4]) + struct.pack("!I", LEASE) + b"\xff"
        self.send(udp((GATEWAY_IP, 67), (b"\xff" * 4, 68), reply, b"\xff" * 6))

    def dns(self, server, client, query: bytes):
        name = dns_name(query)
        if not wants_v4(query):
            # The name has no such address, or does not exist.
            flags = 0x8180 if name == "wolfos.test" else 0x8183
            self.send(udp(server, client, query[:2] + struct.pack("!HHHHH", flags, 1, 0, 0, 0) + query[12:]))
            return
        self.names.append((name, query[:2], client[1]))
        other = bytes([query[0] ^ 0x55, query[1]])
        # Off the path: another id, another port, another server.
        for source, target, answer in (
                (server, client, dns_answer(query, FORGED_IP, other)),
                (server, (client[0], client[1] ^ 1), dns_answer(query, FORGED_IP)),
                ((GATEWAY_IP, 53), client, dns_answer(query, FORGED_IP))):
            self.send(udp(source, target, answer))
            self.forged += 1
        # The first question of all is lost, and must be asked again.
        if not self.lose("dns"):
            self.send(udp(server, client, dns_answer(query, SERVER_IP if name == "wolfos.test" else None)))

    def tcp(self, server, client, segment: bytes):
        seq, ack, offset, flags, window = struct.unpack("!IIBBH", segment[4:16])
        data = segment[(offset >> 4) * 4:]
        self.log.append(f"tcp {server[1]} seq={seq} ack={ack} flags={flags:#x} window={window} bytes={len(data)}")
        if server != (SERVER_IP, 80):
            self.problems.append(f"a connection to {server}, which is nowhere")
            return
        key = client[1]
        # Each of these is lost once: the SYN, the request, the FIN.
        if flags & (SYN | FIN) or data:
            if self.lose((flags & (SYN | FIN), bool(data))):
                return
        if flags & SYN and key not in self.streams:
            self.streams[key] = Stream(self, server, client, seq)
        elif key in self.streams:
            self.streams[key].segment(seq, ack, flags, window, data)

    def check(self, unknown: int = 1, asked: tuple[str, ...] = ("/",)) -> str | None:
        """What was wrong with what the guest sent, if anything; it asked
        `unknown` times for a name that does not exist, and for the pages
        `asked`, one after the other."""
        if self.problems:
            return "; ".join(self.problems[:5])
        if self.leased != 1:
            return f"{self.leased} leases for one"
        if [name for name, _, _ in self.names] != ["wolfos.test", "wolfos.test"] + ["nobody.test"] * unknown:
            return f"names asked for: {self.names}"
        (_, first, one), _, (_, second, two) = self.names[:3]
        if first == second or one == two or min(one, two) < 49152:
            return f"predictable DNS questions: {self.names}"
        if len(self.streams) != len(asked):
            return f"{len(self.streams)} connections for {len(asked)}"
        for page, stream in zip(asked, self.streams.values()):
            if stream.request != f"GET {page} HTTP/1.0\r\nHost: wolfos.test\r\n\r\n".encode():
                return f"asked for {stream.request}"
            if not stream.done():
                return "a connection did not end cleanly on both sides"
        if self.lost != 4:
            return f"{self.lost} packets lost, want 4"
        return None
