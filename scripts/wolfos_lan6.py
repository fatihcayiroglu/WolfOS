"""A small network in user space that speaks only IPv6 (ADR-0463).

The router advertises a prefix and that addresses are also leased; a DHCPv6
server leases one and names the DNS server; a DNS server knows two names; an
HTTP and a UDP echo server live behind the router. Here others also call the
guest: a neighbour, and a stranger behind the router, whose path is narrower
than the network. It misbehaves as real networks do, and as liars do: lost and
overtaken segments, forged advertisements and answers.
"""
from pathlib import Path
import struct
import time

from qemu_virtio_net_smoke import GATEWAY_IP, GUEST_MAC, ones_complement
import wolfos_lan
from wolfos_lan import ACK, FIN, RST, SYN, Lan, checksum, dns_name, ethernet


def ip(text: str) -> bytes:
    import ipaddress
    return ipaddress.IPv6Address(text).packed


PREFIX, LEASED = ip("2001:db8:1::"), ip("2001:db8:1::1234")
FORGED_PREFIX = ip("2001:db8:bad::")
ROUTER, DNS, NEIGHBOUR = ip("fe80::1"), ip("2001:db8:1::53"), ip("2001:db8:1::77")
SERVER, STRANGER, FORGED = ip("2001:db8:80::80"), ip("2001:db8:99::1"), ip("2001:db8:66::66")
ALL_NODES, ALL_SERVERS = ip("ff02::1"), ip("ff02::1:2")
NONE = bytes(16)
NARROW = 1300
# The stranger is this many seconds away.
FAR = 0.05
MSS = 1440


def pseudo(source: bytes, target: bytes, protocol: int, length: int) -> bytes:
    return source + target + struct.pack("!IHBB", length, 0, 0, protocol)


def ipv6(source: bytes, target: bytes, protocol: int, payload: bytes, hops: int = 64) -> bytes:
    to = b"\x33\x33" + target[12:] if target[0] == 0xff else GUEST_MAC
    return ethernet(0x86dd, struct.pack("!IHBB", 6 << 28, len(payload), protocol, hops) + source + target + payload, to)


def with_checksum(source: bytes, target: bytes, protocol: int, data: bytes, at: int) -> bytes:
    data = data[:at] + b"\0\0" + data[at + 2:]
    total = checksum(pseudo(source, target, protocol, len(data)) + data)
    return data[:at] + (total if any(total) else b"\xff\xff") + data[at + 2:]


def icmp(source: bytes, target: bytes, data: bytes, hops: int = 255) -> bytes:
    return ipv6(source, target, 58, with_checksum(source, target, 58, data, 2), hops)


def udp(source, target, data: bytes) -> bytes:
    header = struct.pack("!HHHH", source[1], target[1], 8 + len(data), 0)
    return ipv6(source[0], target[0], 17, with_checksum(source[0], target[0], 17, header + data, 6))


def tcp(source, target, seq: int, ack: int, flags: int, data: bytes = b"", window: int = 65535) -> bytes:
    options = struct.pack("!BBH", 2, 4, MSS) if flags & SYN else b""
    header = struct.pack("!HHIIBBHHH", source[1], target[1], seq & 0xFFFFFFFF, ack & 0xFFFFFFFF,
                         (20 + len(options)) << 2, flags, window, 0, 0) + options
    return ipv6(source[0], target[0], 6, with_checksum(source[0], target[0], 6, header + data, 16))


def advertisement(prefix: bytes) -> bytes:
    """Hop limit 64, managed, 1800 s, one prefix to make addresses from."""
    return (struct.pack("!BBHBBHII", 134, 0, 0, 64, 0x80, 1800, 0, 0) + b"\1\1" + wolfos_lan.ROUTER_MAC
            + struct.pack("!BBBBIII", 3, 4, 64, 0xC0, 86400, 14400, 0) + prefix)


def dns_answer(query: bytes, addresses: dict, identifier: bytes | None = None) -> bytes:
    """`addresses` maps names to addresses; one that exists has no A record."""
    address = addresses.get(dns_name(query))
    found = address and query[-4:-2] == b"\0\x1c"
    header = (identifier or query[:2]) + struct.pack("!HHHHH", 0x8180 if address else 0x8183, 1, 1 if found else 0, 0, 0)
    return header + query[12:] + (b"\xc0\x0c" + struct.pack("!HHIH", 28, 1, 60, 16) + address if found else b"")


class Stream(wolfos_lan.Stream):
    """The HTTP server's end; now and then a segment overtakes another."""
    held = None
    mss = MSS

    def send(self, seq, flags, data=b""):
        segment = tcp(self.source, self.target, seq, self.expect, flags, data)
        if self.held:
            self.lan.send(segment)
            self.lan.send(self.held)
            self.held = None
            self.lan.overtaken += 1
        elif data and (seq - self.start) // self.mss % 5 == 1:
            self.held = segment
        else:
            self.lan.send(segment)


class Caller:
    """A client of the guest: asks for a page, and keeps what comes."""

    def __init__(self, lan, source, target, request: bytes):
        self.lan, self.source, self.target, self.request = lan, source, target, request
        self.seq, self.expect, self.start = 0x20000000, 0, None
        self.data, self.answer, self.sizes = {}, b"", []
        self.refused = self.finished = False
        self.send(SYN)

    def send(self, flags, data=b"", ahead=0):
        # A window for a few segments: what waits for it goes in full ones.
        segment = tcp(self.source, self.target, self.seq + ahead, self.expect, flags, data, 4 * MSS)
        if self.source[0] == STRANGER:
            self.lan.later.append((time.monotonic() + FAR, segment))
        else:
            self.lan.send(segment)

    def segment(self, seq, ack, flags, window, data):
        if flags & RST:
            self.refused = True
        elif flags & SYN:
            if self.start is None:
                self.start, self.expect = seq, seq + 1
                self.seq += 1
                self.send(ACK)
                # The second half comes first.
                half = len(self.request) // 2
                self.send(ACK, self.request[half:], half)
                self.send(ACK, self.request[:half])
                self.seq += len(self.request)
        elif data or flags & FIN:
            if data and self.lan.lose((self.source, seq)) if (seq - self.start) % 9 == 4 and self.lan.losses < 6 else False:
                self.lan.losses += 1
                return
            self.sizes.append(len(data))
            self.data[seq] = (data, bool(flags & FIN))
            while self.expect in self.data and not self.finished:
                data, self.finished = self.data.pop(self.expect)
                self.answer += data
                self.expect += len(data) + self.finished
            self.send(ACK)
            if self.finished:
                self.send(FIN | ACK)


class Lan6(Lan):
    def __init__(self, root: Path, page: bytes):
        super().__init__(root, page)
        self.overtaken = self.losses = self.solicited = self.probed = self.narrowed = 0
        self.later = []
        self.reports, self.letters, self.callers, self.found, self.pongs = [], [], {}, set(), 0
        self.leases, self.echoed = [], 0
        self.names_known = {"wolfos.test": SERVER, "echo.test": SERVER}

    def frame(self, frame: bytes):
        if frame[6:12] != GUEST_MAC:
            return self.problems.append(f"a frame from {frame[6:12].hex()}")
        kind, body = struct.unpack("!H", frame[12:14])[0], frame[14:]
        if kind in (0x0806, 0x0800):
            # Nobody speaks IPv4 here, and it may go on asking. Only the
            # proof's own pings, after the desktop, are answered.
            if kind == 0x0800 and body[9] == 1 and body[16:20] == GATEWAY_IP:
                super().frame(frame)
            return None
        version, length, protocol, hops = struct.unpack("!IHBB", body[:8])
        source, target, data = body[8:24], body[24:40], body[40:40 + length]
        if kind != 0x86dd or version >> 28 != 6 or len(data) != length:
            return self.problems.append(f"a frame of type {kind:#x} or a bad IPv6 header")
        if source[:8] == FORGED_PREFIX[:8]:
            self.problems.append("an address from a forged advertisement")
        if target[0] == 0xff and frame[:6] != b"\x33\x33" + target[12:]:
            self.problems.append(f"a multicast to {frame[:6].hex()}")
        alert = protocol == 0
        if alert:
            if data[:8] != bytes([58, 0, 5, 2, 0, 0, 1, 0]) or hops != 1:
                self.problems.append(f"a strange hop-by-hop header {data[:8].hex()}")
            protocol, data = 58, data[8:]
        if ones_complement(pseudo(source, target, protocol, len(data)) + data) != 0xFFFF:
            return self.problems.append(f"a bad checksum in protocol {protocol}")
        self.log.append(f"{protocol} to {target.hex()} {data[:16].hex()} bytes={len(data)}")
        if protocol == 58:
            return self.icmp(source, target, data, hops, alert)
        ports = struct.unpack("!HH", data[:4])
        if protocol == 17:
            return self.datagram((source, ports[0]), (target, ports[1]), data[8:])
        if protocol == 6:
            return self.segment((source, ports[0]), (target, ports[1]), frame, data)
        return self.problems.append(f"protocol {protocol}")

    def tick(self):
        while self.later and self.later[0][0] <= time.monotonic():
            self.send(self.later.pop(0)[1])

    def icmp(self, source, target, data, hops, alert):
        kind = data[0]
        if kind == 143 and alert:
            self.reports.append(data)
        elif kind == 129:
            self.pongs += data[4:] == b"\0\7\0\1are you there?"
        elif hops != 255 or alert:
            self.problems.append(f"neighbour discovery with hop limit {hops}")
        elif kind == 133:
            self.solicited += 1
            # Sent from outside, from no router, and then the real one.
            self.send(icmp(ROUTER, ALL_NODES, advertisement(FORGED_PREFIX), 64))
            self.send(icmp(FORGED, ALL_NODES, advertisement(FORGED_PREFIX)))
            self.forged += 2
            self.send(icmp(ROUTER, ALL_NODES, advertisement(PREFIX)))
        elif kind == 135:
            wanted = data[8:24]
            if source == NONE:
                self.probed += 1
            elif wanted in (ROUTER, DNS, NEIGHBOUR):
                self.send(icmp(wanted, source, struct.pack("!BBHI", 136, 0, 0, 0x60000000) + wanted + b"\2\1" + wolfos_lan.ROUTER_MAC))
            else:
                self.problems.append(f"looked for {wanted.hex()}, which is not on this network")
        elif kind == 136:
            if data[24:32] != b"\2\1" + GUEST_MAC:
                self.problems.append("a neighbour advertisement without its address")
            self.found.add(data[8:24])
        else:
            self.problems.append(f"ICMPv6 type {kind}")

    def datagram(self, source, target, data):
        if target == (ALL_SERVERS, 547) and source[1] == 546 and source[0][:2] == b"\xfe\x80":
            self.dhcp6(source, data)
        elif target == (DNS, 53):
            self.names.append((dns_name(data), data[:2], source[1]))
            other = bytes([data[0] ^ 0x55, data[1]])
            lies = dict.fromkeys(self.names_known, FORGED)
            self.send(udp(target, source, dns_answer(data, lies, other)))
            self.send(udp((NEIGHBOUR, 53), source, dns_answer(data, lies)))
            self.forged += 2
            if not self.lose("dns"):
                self.send(udp(target, source, dns_answer(data, self.names_known)))
        elif target == (SERVER, 7):
            # From somebody else first; and the first of all is lost.
            self.send(udp((FORGED, 7), source, b"lies\n"))
            self.forged += 1
            if not self.lose("letter"):
                self.echoed += 1
                self.send(udp(target, source, data.upper()))
        elif source[1] == 9:
            self.letters.append((source, target, data))
        else:
            self.problems.append(f"a datagram to {target}")

    def dhcp6(self, source, data):
        options, at = {}, 4
        while at < len(data):
            code, length = struct.unpack("!HH", data[at:at + 4])
            options[code] = data[at + 4:at + 4 + length]
            at += 4 + length
        option = lambda code, value: struct.pack("!HH", code, len(value)) + value
        kind = {1: 2, 3: 7}[data[0]]
        self.leases.append(data[0])
        address = option(5, LEASED + struct.pack("!II", 14400, 86400))
        self.send(udp((ROUTER, 547), source, bytes([kind]) + data[1:4] + option(1, options[1]) + option(2, b"\0\3\0\1router")
                      + option(3, options[3][:4] + struct.pack("!II", 7200, 11520) + address) + option(23, DNS)))

    def segment(self, source, target, frame, data):
        seq, ack, offset, flags, window = struct.unpack("!IIBBH", data[4:16])
        payload = data[(offset >> 4) * 4:]
        caller = self.callers.get((target, source))
        if caller:
            if target[0] == STRANGER and len(frame) - 14 > NARROW:
                self.narrowed += 1
                self.send(icmp(ROUTER, source[0], struct.pack("!BBHI", 2, 0, 0, NARROW) + frame[14:14 + 1232], 64))
                return
            caller.segment(seq, ack, flags, window, payload)
        elif target == (SERVER, 80):
            if (flags & (SYN | FIN) or payload) and self.lose((flags & (SYN | FIN), bool(payload))):
                return
            if flags & SYN and source[1] not in self.streams:
                self.streams[source[1]] = Stream(self, target, source, seq)
            elif source[1] in self.streams:
                self.streams[source[1]].segment(seq, ack, flags, window, payload)
        else:
            self.problems.append(f"a segment to {target}")

    # What the test asks of this side; the network's thread answers.

    def call(self, source: bytes, port: int, to_port: int, guest: bytes) -> Caller:
        key = ((source, port), (guest, to_port))
        # Known before its first segment can be answered.
        caller = Caller.__new__(Caller)
        self.callers[key] = caller
        caller.__init__(self, *key, b"GET /page HTTP/1.0\r\nHost: guest\r\n\r\n")
        return caller

    def ping(self, guest: bytes):
        self.send(icmp(NEIGHBOUR, guest, b"\x80\0\0\0\0\7\0\1are you there?", 64))

    def look_for(self, guest: bytes):
        self.send(icmp(NEIGHBOUR, b"\xff\2" + bytes(9) + b"\1\xff" + guest[13:],
                       struct.pack("!BBHI", 135, 0, 0, 0) + guest + b"\1\1" + wolfos_lan.ROUTER_MAC))

    def letter(self, source: bytes, guest: bytes, port: int, data: bytes):
        self.send(udp((source, 4000), (guest, port), data))

    def check(self) -> str | None:
        """What was wrong with what the guest sent, if anything."""
        if self.problems:
            return "; ".join(self.problems[:5])
        if self.leases != [1, 3]:
            return f"DHCPv6 messages {self.leases}, want one lease"
        if not self.solicited or self.probed < 3 or not self.reports:
            return f"{self.solicited} solicitations, {self.probed} probes, {len(self.reports)} group reports"
        stream, = self.streams.values()
        if stream.request != b"GET / HTTP/1.0\r\nHost: wolfos.test\r\n\r\n" or not stream.done():
            return f"asked for {stream.request}, ended {stream.done()}"
        if self.echoed != 1 or not self.overtaken or not self.narrowed or self.losses < 3:
            return f"echoed {self.echoed}, overtaken {self.overtaken}, narrowed {self.narrowed}, lost {self.losses}"
        return None
