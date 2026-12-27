#!/usr/bin/env python3
"""Require WolfOS's virtio-net path to move packets through QEMU's device.

The validator starts a UDP echo server on 127.0.0.1:47011, then boots the
virtio-net-smoke kernel with one modern (non-transitional) virtio-net-pci
device on QEMU's user-mode network and a packet capture of that network.
Before it touches the device the kernel seeds its generator from the CPU's
RDSEED (RDRAND alone in the MSI-X flavor, so the fallback runs too)
(ADR-0223). The kernel must then find
the device, negotiate VERSION_1 and MAC only, build
one receive and one transmit queue, lease its address from QEMU's DHCP
server and renew and rebind that lease on its own clock, ask the gateway's
Ethernet address
with ARP, ping the gateway four times, and send 24 UDP datagrams to the
gateway's port 47011, which QEMU forwards to the echo server; the last
four go out before any answer is read. Every answer must come back. It
then opens a TCP connection to the gateway's port 47012, which QEMU
forwards to the validator's TCP echo server, sends 3000 bytes, reads them
back, closes its side and takes the server's close (ADR-0386). The
kernel then resets the device, clears bus mastering, unmaps its pages and
returns its frames.

After QEMU exits the validator checks, without trusting anything the
kernel printed, that the capture holds exactly the frames the kernel says
it sent and received, with valid IPv4, ICMP and UDP checksums, and that
the echo server received the 24 datagrams in order. Every TCP segment in
the capture has a valid checksum; the guest's SYN, data and FIN, and the
host's, follow the sequence numbers the kernel named; and the TCP echo
server received exactly the 3000 bytes.

This shows the driver works with QEMU's model of the device. It says
nothing about physical network hardware.
"""
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading

GUEST_MAC = bytes.fromhex("525400123456")
GATEWAY_MAC = bytes.fromhex("52550a000202")
BROADCAST = b"\xff" * 6
GUEST_IP = bytes([10, 0, 2, 15])
GATEWAY_IP = bytes([10, 0, 2, 2])
ECHO_PORT = 47011
LOCAL_PORT = 40000
PING_ID = 0x574F
PINGS = 4
PING_DATA = b"WOLFOS-VIRTIO-NET-PING-0123456789"
DATAGRAMS = 24
BATCH = 4
QUEUE_SIZE = 8
VERSION_1 = 1 << 32
NET_MAC = 1 << 5
ACCESS_PLATFORM = 1 << 33
# DHCP (refs/libslirp-v4.7.0/bootp.c): QEMU leases the first address of
# its pool for LEASE_TIME (24 hours) with itself as server and router. The
# kernel draws its transaction id from its generator and names it on the
# DHCP line; the capture must use that id and no other.
DHCP_DNS = bytes([10, 0, 2, 3])
NETMASK = bytes([255, 255, 255, 0])
LEASE_SECONDS = 24 * 3600
# QEMU names no T1 or T2, so the client takes FreeBSD dhclient's defaults
# (refs/freebsd-14.1/sbin-dhclient-dhclient.c, dhcpack): half the lease,
# and seven quarters of that. Its own clock reads 0 at the first lease; the
# kernel hands it T1, then the renewed lease's T2 plus one second.
RENEW_SECONDS = LEASE_SECONDS // 2
REBIND_SECONDS = RENEW_SECONDS // 4 * 7
RENEWED_AT = RENEW_SECONDS
REBOUND_AT = RENEWED_AT + REBIND_SECONDS + 1
# DISCOVER, REQUEST, the renewal and the rebinding; each answered once.
DHCP_SENT = 4
COOKIE = bytes([99, 130, 83, 99])
# The validator's DNS responder, reached through the gateway like the echo
# server, so the answer does not depend on the CI machine's resolver.
DIRECT_PORT = 47054
TIMED = re.compile(r"(?m)^WOLFOS_DNS_TIMED clock=hpet retry=2 timeout=2 cancelled=1 late_rejected=1\r?$")
DNS_PORT = 47053
# The query's id and source port come from the kernel's generator and are
# named on the DNS line; the port from the dynamic range (RFC 6335).
DNS_PORT_LOW = 49152
DNS_PORT_HIGH = 65535
DNS_NAME = "wolfos.test"
DNS_TARGET = "host.wolfos.test"
DNS_ADDRESS = bytes([192, 0, 2, 10])
DNS_CNAME_TTL = 300
DNS_A_TTL = 60
# The TCP echo server (ADR-0386), reached through the gateway like the UDP
# one; the kernel draws its port and initial sequence number.
TCP_PORT = 47012
TCP_BYTES = 3000
TCP_LOCAL_MSS = 1460
TCP_SYN, TCP_FIN, TCP_RST, TCP_ACK = 0x02, 0x01, 0x04, 0x10


def tcp_payload() -> bytes:
    """`WOLFOS-TCP-` and then bytes counting up, as the kernel sends."""
    tag = b"WOLFOS-TCP-"
    return tag + bytes(n % 251 for n in range(TCP_BYTES - len(tag)))

FORBIDDEN = (
    "WOLFOS_VIRTIO_NET_ERROR",
    "WOLFOS_VIRTIO_NET_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
# Seeding draws: the eight of the self-test and eight credited with 32
# bits each (kernel/src/entropy.rs).
SEED_DRAWS = 16
ENTROPY = re.compile(
    r"(?m)^WOLFOS_ENTROPY source=(rdseed|rdrand) fallback=(rdrand|none) self_test=8 "
    r"seeded_bits=256 fallbacks=([0-9]+)\r?$"
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) bar=([0-5]) base=(0x[0-9a-f]+) common=(0x[0-9a-f]+) "
    r"notify=(0x[0-9a-f]+) multiplier=([0-9]+) isr=(0x[0-9a-f]+) config=(0x[0-9a-f]+) "
    r"bus_master_was_on=([01])\r?$"
)
DEVICE = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_DEVICE mac=([0-9a-f:]{17}) features_offered=(0x[0-9a-f]{16}) "
    r"features_accepted=(0x[0-9a-f]{16}) num_queues=([0-9]+) rx_max=([0-9]+) "
    r"tx_max=([0-9]+) queue_size=([0-9]+)\r?$"
)
MSIX = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_MSIX table_size=([0-9]+) entries=2 rx_vector=0x46 tx_vector=0x47 "
    r"config_vector=none apic=([0-9]+) rx_messages=([0-9]+) tx_messages=([0-9]+) eoi=([0-9]+) "
    r"wakeups=([0-9]+) spurious=0 pending_after=0 lapic_idle=1 restored=1\r?$"
)


def session_patterns(tag: str, tail: str) -> dict:
    """The lines `net_session::report` prints for the NIC proof `tag`, the
    last of them ending with `tail`."""
    start = rf"(?m)^WOLFOS_{tag}_"
    return {
        "DHCP": re.compile(
            start + r"DHCP xid=(0x[0-9a-f]{8}) address=([0-9.]+) server=([0-9.]+) "
            r"netmask=([0-9.]+|none) router=([0-9.]+|none) dns=([0-9.]+|none) lease=([0-9]+) "
            r"t1=([0-9]+) t2=([0-9]+) renewed_at=([0-9]+) rebound_at=([0-9]+) extended=([0-9]+) "
            r"sent=([0-9]+)\r?$"
        ),
        "DNS": re.compile(
            start + r"DNS id=(0x[0-9a-f]{4}) local_port=([0-9]+) name=(\S+) "
            r"server=([0-9.]+):([0-9]+) address=([0-9.]+) addresses=([0-9]+) aliases=([0-9]+) ttl=([0-9]+)\r?$"
        ),
        "TCP": re.compile(
            start + r"TCP local_port=([0-9]+) iss=(0x[0-9a-f]{8}) server=([0-9.]+):([0-9]+) "
            r"mss=([0-9]+) sent_bytes=([0-9]+) echoed_bytes=([0-9]+) segments_sent=([0-9]+) "
            r"segments_taken=([0-9]+) dropped=([0-9]+) retransmitted=([0-9]+) state=(\w+)\r?$"
        ),
        "OK": re.compile(
            start + r"OK gateway=([0-9a-f:]{17}) pings=([0-9]+) datagrams=([0-9]+) "
            r"replies=([0-9]+) batch=([0-9]+) rx_frames=([0-9]+) tx_frames=([0-9]+) "
            r"answered=([0-9]+) ignored=([0-9]+) dropped=([0-9]+) max_tx_in_flight=([0-9]+)"
            + tail + r"\r?$"
        ),
    }


SESSION = session_patterns("VIRTIO_NET", " reset=1 bus_master_left=0 frames_returned=1 unmapped=1")
OK = SESSION["OK"]


def dns_name(name: str) -> bytes:
    return b"".join(bytes([len(label)]) + label.encode() for label in name.split(".")) + b"\0"


def dns_query(identifier: int) -> bytes:
    """The one query the guest must send: id `identifier`, recursion
    desired, one question, the A records of DNS_NAME."""
    return struct.pack("!HHHHHH", identifier, 0x0100, 1, 0, 0, 0) + dns_name(DNS_NAME) + struct.pack("!HH", 1, 1)


def dns_response(query: bytes) -> bytes | None:
    """The responder's answer to `query`, or None for anything but the A
    question for DNS_NAME. The answer uses compression the way servers do:
    the CNAME's owner points at the question, its data is a label and a
    pointer to the question, and the A record's owner points at that data."""
    question = dns_name(DNS_NAME) + struct.pack("!HH", 1, 1)
    if len(query) != 12 + len(question) or query[12:] != question:
        return None
    if struct.unpack("!HH", query[4:8]) != (1, 0) or query[2] & 0xF8:
        return None
    header = query[:2] + struct.pack("!HHHHH", 0x8180, 1, 2, 0, 0)
    target = 12 + len(question) + 12
    alias = b"\x04host\xc0\x0c"
    cname = b"\xc0\x0c" + struct.pack("!HHIH", 5, 1, DNS_CNAME_TTL, len(alias)) + alias
    a = struct.pack("!BBHHIH", 0xC0, target, 1, 1, DNS_A_TTL, 4) + DNS_ADDRESS
    return header + question + cname + a


def direct_answer(query):
    return (query[:2] + struct.pack("!HHHHH", 0x8180, 1, 1, 0, 0) + query[12:]
            + b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 60, 4) + bytes([192, 0, 2, 42]))


def timed_packets(identifier, port):
    for case in (1, 2, 3):
        local = DNS_PORT_LOW + (port - DNS_PORT_LOW + case) % 16384
        query = dns_query((identifier + case) & 65535)
        request_packet = ("udp", GUEST_IP, GATEWAY_IP, local, DIRECT_PORT, query)
        yield request_packet
        if case != 3:
            yield request_packet
        if case != 2:
            yield ("udp", GATEWAY_IP, GUEST_IP, DIRECT_PORT, local, direct_answer(query))


def check_dns(line) -> str | None:
    if line.group(3) != DNS_NAME:
        return f"DNS query for {line.group(3)}, want {DNS_NAME}"
    if not DNS_PORT_LOW <= int(line.group(2)) <= DNS_PORT_HIGH:
        return f"DNS source port {line.group(2)} outside the dynamic range {DNS_PORT_LOW}..{DNS_PORT_HIGH}"
    if (line.group(4), int(line.group(5))) != (dotted(GATEWAY_IP), DNS_PORT):
        return f"DNS server {line.group(4)}:{line.group(5)}, want the gateway's port {DNS_PORT}"
    if line.group(6) != dotted(DNS_ADDRESS) or int(line.group(7)) != 1:
        return f"DNS answer {line.group(6)} ({line.group(7)} addresses), want {dotted(DNS_ADDRESS)} alone"
    if int(line.group(8)) != 1:
        return f"{line.group(8)} aliases followed, want the one CNAME"
    if int(line.group(9)) != min(DNS_CNAME_TTL, DNS_A_TTL):
        return f"TTL {line.group(9)}, want the smallest of the records used"
    return None


def dotted(address: bytes) -> str:
    return ".".join(str(octet) for octet in address)


def check_dhcp(line, confirmed: int = 0) -> str | None:
    """`confirmed` counts leases confirmed after the link came back."""
    want = [dotted(GUEST_IP), dotted(GATEWAY_IP), dotted(NETMASK), dotted(GATEWAY_IP), dotted(DHCP_DNS)]
    if [line.group(i) for i in range(2, 7)] != want:
        return "the DHCP lease is not QEMU's (address, server, netmask, router, dns): " + " ".join(
            line.group(i) for i in range(2, 7))
    if int(line.group(7)) != LEASE_SECONDS:
        return f"lease of {line.group(7)} s, want QEMU's {LEASE_SECONDS}"
    times = [int(line.group(i)) for i in range(8, 12)]
    if times != [RENEW_SECONDS, REBIND_SECONDS, RENEWED_AT, REBOUND_AT]:
        return f"lease times t1, t2, renewed_at, rebound_at are {times}, want " + str(
            [RENEW_SECONDS, REBIND_SECONDS, RENEWED_AT, REBOUND_AT])
    if int(line.group(12)) != 2 + confirmed:
        return f"the lease was extended {line.group(12)} times, want a renewal and a rebinding"
    if int(line.group(13)) != DHCP_SENT + confirmed:
        return f"{line.group(13)} DHCP messages sent, want a discover, a request, a renewal and a rebinding"
    return None


def request(number: int) -> bytes:
    return b"WOLFOS-NET-%02d" % number


def reply(number: int) -> bytes:
    return b"ECHO:" + request(number)


def mac_text(mac: bytes) -> str:
    return ":".join(f"{byte:02x}" for byte in mac)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_msix(msix) -> str | None:
    """The MSI-X line of the interrupt-driven flavor (ADR-0215)."""
    if int(msix.group(1)) < 2:
        return f"MSI-X table of {msix.group(1)} entries, need 2"
    rx, tx, eoi, wakeups = (int(msix.group(i)) for i in (3, 4, 5, 6))
    if rx == 0 or tx == 0:
        return "a queue never sent an MSI-X message"
    if eoi != rx + tx:
        return f"eoi={eoi}, want one per message ({rx + tx})"
    if not 1 <= wakeups <= rx + tx:
        return f"wakeups={wakeups} not earned by the {rx + tx} messages"
    return None


def check_session(output: str, patterns: dict, flapped: bool = False):
    """The lines of one network session: (problem, matches by name, counts).
    `flapped` sessions end with the link pulled and put back: three pings
    into the void, the lease confirmed and one more ping."""
    entropy, problem = one(ENTROPY, output, "ENTROPY")
    if problem:
        return problem, None, None
    source, fallback, fallbacks = entropy.group(1), entropy.group(2), int(entropy.group(3))
    if source == "rdrand" and fallback != "none":
        return "RDRAND named as the fallback of itself", None, None
    if fallback == "none" and fallbacks:
        return f"{fallbacks} draws from a fallback the kernel says it does not have", None, None
    if fallbacks > SEED_DRAWS:
        return f"{fallbacks} fallback draws, more than the {SEED_DRAWS} draws seeding takes", None, None
    ok, problem = one(patterns["OK"], output, "OK")
    if problem:
        return problem, None, None
    dhcp, problem = one(patterns["DHCP"], output, "DHCP")
    if problem:
        return problem, None, None
    problem = check_dhcp(dhcp, int(flapped))
    if problem:
        return problem, None, None
    dns, problem = one(patterns["DNS"], output, "DNS")
    if problem:
        return problem, None, None
    problem = check_dns(dns)
    if problem:
        return problem, None, None
    timed, problem = one(TIMED, output, "timed DNS")
    if problem or output.count("WOLFOS_DNS_TIMED") != 1:
        return "missing or duplicate timed DNS proof", None, None
    tcp, problem = one(patterns["TCP"], output, "TCP")
    if problem:
        return problem, None, None
    tcp_port, tcp_iss, segments = int(tcp.group(1)), int(tcp.group(2), 16), int(tcp.group(8))
    if not DNS_PORT_LOW <= tcp_port <= DNS_PORT_HIGH or tcp_port == int(dns.group(2)):
        return f"TCP local port {tcp_port} is not a dynamic port of its own", None, None
    if (tcp.group(3), int(tcp.group(4))) != ("10.0.2.2", TCP_PORT):
        return "the TCP server is not the gateway's echo port", None, None
    if int(tcp.group(5)) != TCP_LOCAL_MSS:
        return f"TCP MSS {tcp.group(5)}, want {TCP_LOCAL_MSS}, which QEMU and the guest both take", None, None
    if (int(tcp.group(6)), int(tcp.group(7))) != (TCP_BYTES, TCP_BYTES):
        return f"TCP sent {tcp.group(6)} and had {tcp.group(7)} echoed, want {TCP_BYTES}", None, None
    if tcp.group(12) != "TimeWait":
        return f"TCP ended in {tcp.group(12)}, want TimeWait after both closes", None, None
    if ok.group(1) != mac_text(GATEWAY_MAC):
        return f"gateway {ok.group(1)}, want QEMU's {mac_text(GATEWAY_MAC)}", None, None
    if int(ok.group(2)) != PINGS:
        return f"{ok.group(2)} ping replies, want {PINGS}", None, None
    if (int(ok.group(3)), int(ok.group(4))) != (DATAGRAMS, DATAGRAMS):
        return f"{ok.group(4)} of {ok.group(3)} datagrams answered, want {DATAGRAMS}", None, None
    if int(ok.group(5)) != BATCH:
        return f"batch {ok.group(5)}, want {BATCH}", None, None
    rx, tx, answered = (int(ok.group(i)) for i in (6, 7, 8))
    if int(ok.group(10)) != 0:
        return f"{ok.group(10)} received frames dropped as malformed", None, None
    after = 5 if flapped else 0
    if tx != after + DHCP_SENT + 1 + PINGS + DATAGRAMS + 6 + answered + segments:
        return (f"tx_frames={tx} does not match DHCP, the ARP request, pings, datagrams, six DNS queries, "
                "answers and TCP segments"), None, None
    # The server's SYN-ACK, its echo in MSS-sized segments and its FIN.
    tcp_least = 1 + -(-TCP_BYTES // TCP_LOCAL_MSS) + 1
    if rx < DHCP_SENT + 1 + PINGS + DATAGRAMS + 3 + tcp_least:
        return f"rx_frames={rx}, fewer than the replies needed", None, None
    if rx < 3 * QUEUE_SIZE:
        return "the receive ring did not wrap", None, None
    if not 1 <= int(ok.group(11)) <= BATCH:
        return f"max_tx_in_flight={ok.group(11)} outside 1..{BATCH}", None, None
    found = {"entropy": entropy, "dhcp": dhcp, "timed": timed, "dns": dns, "tcp": tcp, "ok": ok}
    return None, found, {
        "rx": rx, "tx": tx, "answered": answered, "entropy": source, "fallback": fallback, "fallbacks": fallbacks,
        "xid": int(dhcp.group(1), 16), "dns_id": int(dns.group(1), 16), "dns_port": int(dns.group(2)),
        "tcp_port": tcp_port, "tcp_iss": tcp_iss, "tcp_segments": segments,
        "tcp_retransmitted": int(tcp.group(11)),
    }


def check_evidence(output: str, msix: bool = False):
    """Returns (problem, counts) where counts are the kernel's rx/tx/answered."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}", None
    problem, found, counts = check_session(output, SESSION)
    if problem:
        return problem, None
    begin, problem = one(BEGIN, output, "BEGIN")
    if problem:
        return problem, None
    device, problem = one(DEVICE, output, "DEVICE")
    if problem:
        return problem, None
    lines = [found["entropy"], begin, device, *(found[name] for name in ("dhcp", "timed", "dns", "tcp", "ok"))]
    if msix:
        interrupts, problem = one(MSIX, output, "MSIX")
        if problem:
            return problem, None
        problem = check_msix(interrupts)
        if problem:
            return problem, None
        lines.insert(3, interrupts)
    elif "WOLFOS_VIRTIO_NET_MSIX" in output:
        return "an MSI-X line from the polling flavor", None
    if (begin.group(3), begin.group(4)) != ("0x1af4", "0x1041"):
        return "the function is not a modern virtio-net device (1af4:1041)", None
    base = int(begin.group(6), 16)
    if base == 0 or base % 4096:
        return "the BAR is not an assigned page-aligned address", None
    offsets = [int(begin.group(i), 16) for i in (7, 8, 10, 11)]
    if len(set(offsets)) != 4:
        return "two structures share an offset", None
    if device.group(1) != mac_text(GUEST_MAC):
        return f"MAC {device.group(1)}, want {mac_text(GUEST_MAC)} from the QEMU command line", None
    offered, accepted = int(device.group(2), 16), int(device.group(3), 16)
    if offered & (VERSION_1 | NET_MAC) != VERSION_1 | NET_MAC:
        return "the device does not offer VERSION_1 and MAC", None
    if offered & ACCESS_PLATFORM:
        return "the device offers ACCESS_PLATFORM, which this proof must refuse", None
    if accepted != VERSION_1 | NET_MAC:
        return f"accepted features {device.group(3)}, want VERSION_1 and MAC only", None
    if int(device.group(4)) < 2:
        return "fewer than two queues", None
    if int(device.group(7)) != QUEUE_SIZE:
        return f"queue size {device.group(7)}, want {QUEUE_SIZE}", None
    if min(int(device.group(5)), int(device.group(6))) < QUEUE_SIZE:
        return "the device's queues are smaller than the proof's", None
    order = [m.start() for m in lines]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof", None
    return None, counts


def frames_from_pcap(data: bytes):
    if len(data) < 24:
        raise ValueError("capture shorter than its header")
    magic = struct.unpack_from("<I", data, 0)[0]
    if magic == 0xA1B2C3D4:
        endian = "<"
    elif magic == 0xD4C3B2A1:
        endian = ">"
    else:
        raise ValueError("not a pcap capture")
    if struct.unpack_from(endian + "I", data, 20)[0] != 1:
        raise ValueError("capture is not Ethernet")
    frames, at = [], 24
    while at < len(data):
        if at + 16 > len(data):
            raise ValueError("truncated record header")
        included, original = struct.unpack_from(endian + "II", data, at + 8)
        at += 16
        if included != original or at + included > len(data):
            raise ValueError("truncated frame in capture")
        frames.append(data[at:at + included])
        at += included
    return frames


def ones_complement(data: bytes) -> int:
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return total


def parse_ipv4(frame: bytes):
    """(source, destination, protocol, payload) of a valid IPv4 frame, else None."""
    if len(frame) < 34 or frame[12:14] != b"\x08\x00":
        return None
    header = frame[14:34]
    if header[0] != 0x45 or ones_complement(header) != 0xFFFF:
        return None
    total = struct.unpack("!H", header[2:4])[0]
    if total < 20 or 14 + total > len(frame):
        return None
    return header[12:16], header[16:20], header[9], frame[34:14 + total]


def classify(frame: bytes):
    """A short description of a frame of this proof, or None."""
    if len(frame) < 14:
        return None
    if frame[12:14] == b"\x08\x06" and len(frame) >= 42:
        arp = frame[14:42]
        if arp[:6] != b"\x00\x01\x08\x00\x06\x04":
            return None
        op = struct.unpack("!H", arp[6:8])[0]
        return ("arp", op, arp[8:14], arp[14:18], arp[24:28])
    ip = parse_ipv4(frame)
    if ip is None:
        return None
    source, destination, protocol, payload = ip
    if protocol == 1:
        if len(payload) < 8 or ones_complement(payload) != 0xFFFF:
            return None
        kind, identifier, sequence = payload[0], *struct.unpack("!HH", payload[4:8])
        return ("icmp", kind, source, destination, identifier, sequence, payload[8:])
    if protocol == 17:
        if len(payload) < 8:
            return None
        sport, dport, length, checksum = struct.unpack("!HHHH", payload[:8])
        if length != len(payload):
            return None
        if checksum:
            pseudo = source + destination + struct.pack("!BBH", 0, 17, length)
            if ones_complement(pseudo + payload) != 0xFFFF:
                return None
        return ("udp", source, destination, sport, dport, payload[8:])
    if protocol == 6:
        if len(payload) < 20:
            return None
        header = (payload[12] >> 4) * 4
        pseudo = source + destination + struct.pack("!BBH", 0, 6, len(payload))
        if header < 20 or header > len(payload) or ones_complement(pseudo + payload) != 0xFFFF:
            return None
        sport, dport, seq, ack = struct.unpack("!HHII", payload[:12])
        return ("tcp", source, destination, sport, dport, seq, ack, payload[13] & 0x3F, payload[header:])
    return None


def dhcp_message(item):
    """(op, xid, chaddr, yiaddr, {option: value}, ciaddr) of a classified UDP
    item on the DHCP ports, else None."""
    if item is None or item[0] != "udp" or {item[3], item[4]} != {67, 68}:
        return None
    data = item[5]
    if len(data) < 240 or data[236:240] != COOKIE or data[1:3] != b"\x01\x06":
        return None
    options, at = {}, 240
    while at < len(data) and data[at] != 255:
        if data[at] == 0:
            at += 1
            continue
        if at + 2 > len(data) or at + 2 + data[at + 1] > len(data):
            return None
        options.setdefault(data[at], data[at + 2:at + 2 + data[at + 1]])
        at += 2 + data[at + 1]
    if at >= len(data):
        return None
    return data[0], int.from_bytes(data[4:8], "big"), data[28:34], data[16:20], options, data[12:16]


def check_dhcp_capture(sent, out, back, ordered, want_xid):
    """The guest's first four frames are its DHCP messages: DISCOVER and
    REQUEST broadcast from 0.0.0.0; the renewal sent to the gateway alone,
    from the leased address, which it names only in ciaddr; the rebinding
    broadcast from that address, all with transaction id `want_xid`. QEMU's
    OFFER and three ACKs for the same address reach it in that order, each
    before the guest's next message."""
    selecting = (BROADCAST, bytes(4), b"\xff" * 4, bytes(4))
    want = [
        (1, {}, selecting),
        (3, {50: GUEST_IP, 54: GATEWAY_IP}, selecting),
        (3, {50: None, 54: None}, (GATEWAY_MAC, GUEST_IP, GATEWAY_IP, GUEST_IP)),
        (3, {50: None, 54: None}, (BROADCAST, GUEST_IP, b"\xff" * 4, GUEST_IP)),
    ]
    if len(out) < len(want):
        return "the guest sent fewer frames than its DHCP messages"
    for frame, item, (kind, extra, (mac, source, destination, ciaddr)) in zip(sent, out, want):
        message = dhcp_message(item)
        if message is None:
            return "the guest's first four frames are not its DHCP messages"
        if (frame[0:6], item[1], item[2], item[3], item[4]) != (mac, source, destination, 68, 67):
            return f"the guest's DHCP message type {kind} is not addressed as it must be"
        op, xid, chaddr, yiaddr, options, sent_ciaddr = message
        if (op, xid, chaddr, yiaddr, sent_ciaddr) != (1, want_xid, GUEST_MAC, bytes(4), ciaddr):
            return "a DHCP message from the guest has the wrong op, xid, hardware address or ciaddr"
        if options.get(53) != bytes([kind]) or any(options.get(k) != v for k, v in extra.items()):
            return f"the guest's DHCP message type {kind} does not carry what it must"
    answers = []
    for item in back:
        message = dhcp_message(item)
        if message is None or item[3:5] != (67, 68):
            continue
        op, xid, chaddr, yiaddr, options, _ = message
        if (op, xid, chaddr) == (2, want_xid, GUEST_MAC) and item[1] == GATEWAY_IP:
            answers.append((options.get(53), yiaddr, options.get(54)))
    ack = (b"\x05", GUEST_IP, GATEWAY_IP)
    if answers != [(b"\x02", GUEST_IP, GATEWAY_IP), ack, ack, ack]:
        return f"QEMU's DHCP answers to the guest are not one OFFER then three ACKs: {answers}"
    exchange = []
    for item in ordered:
        message = dhcp_message(item)
        if message is not None and message[1:3] == (want_xid, GUEST_MAC):
            exchange.append((message[0], message[4].get(53)))
    request = [(1, b"\x03"), (2, b"\x05")]
    if exchange != [(1, b"\x01"), (2, b"\x02")] + request * 3:
        return "the guest's DHCP messages and QEMU's answers do not alternate, each message answered before the next"
    return None


def check_tcp_capture(sent, out, back, counts, tcp_received):
    """The guest's segments: SYN from its port and initial sequence number
    with the MSS option, then data and FIN at the sequence numbers that
    follow, all to the gateway's MAC; QEMU's SYN-ACK, the echoed bytes and
    its FIN reach the guest; the echo server got the bytes, once."""
    port, iss = counts["tcp_port"], counts["tcp_iss"]
    mine = [(frame, item) for frame, item in zip(sent, out) if item[0] == "tcp"]
    if len(mine) != counts["tcp_segments"]:
        return f"capture holds {len(mine)} TCP segments from the guest, the kernel sent {counts['tcp_segments']}"
    if any(frame[0:6] != GATEWAY_MAC or item[1:5] != (GUEST_IP, GATEWAY_IP, port, TCP_PORT) for frame, item in mine):
        return "a TCP segment from the guest is not from its port to the echo port through the gateway"
    segments = [item for _, item in mine]
    if not segments or segments[0][7] != TCP_SYN or segments[0][5] != iss:
        return "the guest's first TCP segment is not its SYN at the sequence number it named"
    if any(s[7] & TCP_RST for s in segments):
        return "the guest reset the connection"
    data, fins = {}, []
    for s in segments[1:]:
        if s[8]:
            data.setdefault((s[5] - iss - 1) % 2**32, s[8])
        if s[7] & TCP_FIN:
            # FIN takes the sequence number after the segment's data.
            fins.append((s[5] + len(s[8])) % 2**32)
    stream, at = b"", 0
    while at in data:
        stream += data[at]
        at += len(data[at])
    if stream != tcp_payload() or at != TCP_BYTES:
        return "the guest's TCP data is not the 3000 bytes, in order from its initial sequence number"
    if not fins or any(f != (iss + 1 + TCP_BYTES) % 2**32 for f in fins):
        return "the guest's FIN is missing or not right after its data"
    if counts["tcp_retransmitted"] == 0 and len(fins) != 1:
        return "the guest sent its FIN more than once without a retransmission"
    theirs = [b for b in back if b and b[0] == "tcp" and b[3:5] == (TCP_PORT, port)]
    if not theirs or theirs[0][7] & (TCP_SYN | TCP_ACK) != TCP_SYN | TCP_ACK or theirs[0][6] != (iss + 1) % 2**32:
        return "QEMU's SYN-ACK for the guest's SYN did not reach it first"
    irs = theirs[0][5]
    echoed, at = {}, 0
    for b in theirs[1:]:
        if b[8]:
            echoed.setdefault((b[5] - irs - 1) % 2**32, b[8])
    stream = b""
    while at in echoed:
        stream += echoed[at]
        at += len(echoed[at])
    if stream != tcp_payload():
        return "the echoed TCP bytes did not reach the guest whole and in order"
    if not any(b[7] & TCP_FIN and (b[5] + len(b[8])) % 2**32 == (irs + 1 + TCP_BYTES) % 2**32 for b in theirs):
        return "QEMU's FIN for the connection did not reach the guest"
    if tcp_received != [tcp_payload()]:
        return "the TCP echo server did not receive the 3000 bytes on one connection"
    return None


def check_capture(frames, counts, received, queries, tcp_received):
    sent = [f for f in frames if f[6:12] == GUEST_MAC]
    # QEMU starts virtio-net promiscuous, so every frame the network
    # sends reaches the guest.
    delivered = [f for f in frames if f[6:12] != GUEST_MAC]
    if len(sent) != counts["tx"]:
        return f"capture holds {len(sent)} frames from the guest, the kernel sent {counts['tx']}"
    if len(delivered) != counts["rx"]:
        return f"capture holds {len(delivered)} frames to the guest, the kernel received {counts['rx']}"
    out = [classify(f) for f in sent]
    if any(item is None for item in out):
        return "a frame from the guest is malformed or has a bad checksum"
    back = [classify(f) for f in delivered]
    problem = check_dhcp_capture(sent, out, back, [classify(f) for f in frames], counts["xid"])
    if problem:
        return problem
    if len(out) <= DHCP_SENT or sent[DHCP_SENT][0:6] != BROADCAST or out[DHCP_SENT] != (
            "arp", 1, GUEST_MAC, GUEST_IP, GATEWAY_IP):
        return "the guest's first frame after DHCP is not its ARP request for the gateway"
    pings = [o for o in out if o[0] == "icmp" and o[1] == 8]
    want_pings = [("icmp", 8, GUEST_IP, GATEWAY_IP, PING_ID, n, PING_DATA) for n in range(1, PINGS + 1)]
    if pings != want_pings:
        return "the guest's echo requests are not the four expected"
    problem = check_tcp_capture(sent, out, back, counts, tcp_received)
    if problem:
        return problem
    # The rest of the guest's frames, in order, without its TCP segments.
    keep = [n for n, item in enumerate(out) if item[0] != "tcp"]
    sent, out = [sent[n] for n in keep], [out[n] for n in keep]
    datagrams = [o for o in out[DHCP_SENT:] if o[0] == "udp" and o[4] == ECHO_PORT]
    want = [("udp", GUEST_IP, GATEWAY_IP, LOCAL_PORT, ECHO_PORT, request(n)) for n in range(DATAGRAMS)]
    if datagrams != want:
        return "the guest's datagrams are not the 24 expected, in order"
    for frame, item in zip(sent[DHCP_SENT:], out[DHCP_SENT:]):
        if item[0] in ("icmp", "udp") and frame[0:6] != GATEWAY_MAC:
            return "an IPv4 frame from the guest is not addressed to the gateway's MAC"
    query, port = dns_query(counts["dns_id"]), counts["dns_port"]
    asked = [o for o in out[DHCP_SENT:] if o[0] == "udp" and o[4] != ECHO_PORT]
    timed = list(timed_packets(counts["dns_id"], port))
    cname = ("udp", GUEST_IP, GATEWAY_IP, port, DNS_PORT, query)
    expected = timed + [cname, ("udp", GATEWAY_IP, GUEST_IP, DNS_PORT, port, dns_response(query))]
    actual = [item for item in map(classify, frames) if item and item[0] == "udp"
              and any(p in (DIRECT_PORT, DNS_PORT) for p in item[3:5])]
    if actual != expected:
        return "DNS traffic violates retry, timeout, cancellation or query-before-reply order"
    if asked != [item for item in expected if item[1] == GUEST_IP]:
        return "the guest's DNS traffic does not match the six expected queries"
    if out.index(cname) < len(out) - 1 - counts["answered"]:
        return "the guest's DNS query is not its last frame but answers"
    answers = len(out) - DHCP_SENT - 1 - PINGS - DATAGRAMS - 6
    if answers != counts["answered"]:
        return f"{answers} answers from the guest in the capture, the kernel says {counts['answered']}"
    if not any(b == ("arp", 2, GATEWAY_MAC, GATEWAY_IP, GUEST_IP) for b in back):
        return "no ARP reply from the gateway reached the guest"
    replies = [b for b in back if b and b[0] == "icmp" and b[1] == 0]
    if sorted(r[5] for r in replies if r[4] == PING_ID and r[6] == PING_DATA) != list(range(1, PINGS + 1)):
        return "the four echo replies did not reach the guest"
    echoes = sorted(b[5] for b in back if b and b[0] == "udp" and b[3:5] == (ECHO_PORT, LOCAL_PORT))
    if echoes != sorted(reply(n) for n in range(DATAGRAMS)):
        return "the 24 echo answers did not reach the guest"
    if received != [request(n) for n in range(DATAGRAMS)]:
        return f"the echo server received {len(received)} datagrams, not the 24 expected in order"
    resolved = [b for b in back if b and b[0] == "udp" and b[3:5] == (DNS_PORT, port)]
    if resolved != [("udp", GATEWAY_IP, GUEST_IP, DNS_PORT, port, dns_response(query))]:
        return "the DNS responder's one answer did not reach the guest"
    if queries != [query]:
        return f"the DNS responder received {len(queries)} queries, not the one expected"
    return None


class TcpEchoServer:
    """Accepts connections on 127.0.0.1:`TCP_PORT` and echoes what each
    sends until it closes, then closes too; records each connection's bytes."""

    def __init__(self, port=TCP_PORT):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", port))
        self.sock.listen(1)
        self.sock.settimeout(0.2)
        self.received = []
        self.stopping = threading.Event()
        self.thread = threading.Thread(target=self.serve, daemon=True)

    def serve(self):
        while not self.stopping.is_set():
            try:
                connection, _ = self.sock.accept()
            except socket.timeout:
                continue
            data = b""
            with connection:
                connection.settimeout(10)
                try:
                    while chunk := connection.recv(4096):
                        data += chunk
                        connection.sendall(chunk)
                except OSError:
                    pass
            self.received.append(data)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        self.thread.join()
        self.sock.close()


class EchoServer:
    """Echoes each datagram on `port` with `ECHO:` in front; with `answer`,
    replies with what it returns instead, if anything."""

    def __init__(self, port=ECHO_PORT, answer=None):
        self.answer = answer
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", port))
        self.sock.settimeout(0.2)
        self.received = []
        self.stopping = threading.Event()
        self.thread = threading.Thread(target=self.serve, daemon=True)

    def serve(self):
        while not self.stopping.is_set():
            try:
                data, peer = self.sock.recvfrom(2048)
            except socket.timeout:
                continue
            self.received.append(data)
            response = b"ECHO:" + data if self.answer is None else self.answer(data)
            if response is not None:
                self.sock.sendto(response, peer)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        self.thread.join()
        self.sock.close()


def run(iso: Path, msix: bool = False) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-virtio-net-") as tmp:
        serial = Path(tmp) / "serial.log"
        capture = Path(tmp) / "net.pcap"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            # The kernel's entropy source, refused at startup if QEMU cannot
            # give it (enforce). The polling flavor offers RDSEED, which the
            # kernel prefers; the MSI-X flavor offers RDRAND alone, so its
            # fallback runs too.
            "-cpu", "qemu64,+rdrand,-rdseed,enforce" if msix else "qemu64,+rdrand,+rdseed,enforce",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-nic", "none",
            "-netdev", "user,id=n0,ipv6=off",
            "-device", f"virtio-net-pci,disable-legacy=on,netdev=n0,mac={mac_text(GUEST_MAC)}",
            "-object", f"filter-dump,id=d0,netdev=n0,file={capture}",
        ]
        try:
            # Drop the first request, answer its retry, ignore both timeout
            # attempts and return a late response for the cancelled exchange.
            def respond(data):
                if len(direct.received) == 5:
                    import time
                    time.sleep(0.02)
                return direct_answer(data) if len(direct.received) in (2, 5) else None

            with (EchoServer() as server, EchoServer(DNS_PORT, dns_response) as resolver,
                  EchoServer(DIRECT_PORT, respond) as direct, TcpEchoServer() as tcp_server):
                result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
                received = list(server.received)
                queries = list(resolver.received)
                tcp_received = list(tcp_server.received)
        except OSError as error:
            print(f"FAIL: could not start the echo server, the DNS responder or QEMU: {error}")
            return False
        except subprocess.TimeoutExpired:
            print("FAIL: virtio-net smoke timed out")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem, counts = check_evidence(output, msix)
        # Under TCG, QEMU's RDSEED and RDRAND always deliver, so a draw
        # taken from the fallback means the primary path is broken.
        expected = ("rdrand", "none", 0) if msix else ("rdseed", "rdrand", 0)
        if problem is None and (counts["entropy"], counts["fallback"], counts["fallbacks"]) != expected:
            problem = (f"the kernel seeded from {counts['entropy']} with fallback {counts['fallback']} "
                       f"({counts['fallbacks']} fallback draws), but QEMU offered {expected[0]} with "
                       f"fallback {expected[1]}, and under TCG neither runs dry")
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            try:
                frames = frames_from_pcap(capture.read_bytes())
            except (OSError, ValueError) as error:
                problem = f"capture unreadable: {error}"
            else:
                problem = check_capture(frames, counts, received, queries, tcp_received)
                expected_queries = [item[5] for item in timed_packets(counts["dns_id"], counts["dns_port"])
                                    if item[1] == GUEST_IP]
                if direct.received != expected_queries:
                    problem = "direct DNS listener did not receive exactly five expected requests"
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        how = "driven by MSI-X messages, " if msix else ""
        print(
            f"PASS: WolfOS seeded its generator from {counts['entropy']}; its virtio-net path, {how}negotiated VERSION_1 and MAC with QEMU's modern "
            "virtio-net device, leased 10.0.2.15 from QEMU's DHCP server, renewed and rebound the lease, learned the gateway by ARP, had 4 pings answered and 24 UDP "
            "datagrams echoed by the host, sent 3000 bytes over TCP and had them echoed before both sides closed, checked HPET retry, timeout and cancellation, resolved wolfos.test through a CNAME to 192.0.2.10, with the DHCP "
            "transaction id and the DNS id and source port it drew, all confirmed in QEMU's packet capture, then reset "
            "the device and returned its frames"
        )
        return True


def main() -> int:
    args = sys.argv[1:]
    msix = args[:1] == ["--msix"]
    if msix:
        args = args[1:]
    if len(args) != 1 or not Path(args[0]).is_file():
        print("Usage: qemu_virtio_net_smoke.py [--msix] ISO")
        return 2
    return 0 if run(Path(args[0]), msix) else 1


if __name__ == "__main__":
    sys.exit(main())
