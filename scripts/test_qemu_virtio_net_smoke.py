#!/usr/bin/env python3
import struct
import unittest

from qemu_virtio_net_smoke import (
    timed_packets, BROADCAST, COOKIE, DATAGRAMS, DHCP_DNS, DNS_PORT, DNS_PORT_HIGH, DNS_PORT_LOW, NETMASK, ECHO_PORT, GATEWAY_IP, GATEWAY_MAC, GUEST_IP, GUEST_MAC, LOCAL_PORT,
    PING_DATA, PING_ID, PINGS, TCP_BYTES, TCP_PORT, check_capture, check_evidence, dns_query, dns_response,
    frames_from_pcap, ones_complement, reply, request, tcp_payload,
)

# What a run's kernel drew from its generator, as its lines name them.
DHCP_XID = 0x9E3779B9
DNS_ID = 0xC0DE
DNS_LOCAL_PORT = 51871
TCP_LOCAL_PORT = 50123
TCP_ISS = 0xFFFFF000
TCP_IRS = 0x00001000
# The guest's segments (SYN, the handshake's ACK, three of data, FIN and the
# ACK of the server's FIN) and the server's (SYN-ACK, three of data, FIN).
TCP_OUT, TCP_IN = 7, 5
ENTROPY = "WOLFOS_ENTROPY source=rdseed fallback=rdrand self_test=8 seeded_bits=256 fallbacks=0"


def log(device="0x1041", mac="52:54:00:12:34:56", offered="0x0000000179bf8064",
        accepted="0x0000000100000020", queues=3, size=8, gateway="52:55:0a:00:02:02",
        pings=4, datagrams=24, replies=24, batch=4, rx=36, tx=39, answered=0, dropped=0,
        in_flight=2, boot=True, extra="", msix=None, dhcp=None, dns=None, entropy=ENTROPY, tcp=None):
    lines = [
        "WOLFOS_SMP_OK cpus=2",
        entropy,
        f"WOLFOS_VIRTIO_NET_BEGIN bdf=00:02.0 vendor=0x1af4 device={device} bar=4 "
        "base=0xfebf0000 common=0x0 notify=0x3000 multiplier=4 isr=0x1000 config=0x2000 "
        "bus_master_was_on=0",
        f"WOLFOS_VIRTIO_NET_DEVICE mac={mac} features_offered={offered} "
        f"features_accepted={accepted} num_queues={queues} rx_max=256 tx_max=256 "
        f"queue_size={size}",
        dhcp if dhcp is not None else dhcp_line(),
        "WOLFOS_DNS_TIMED clock=hpet retry=2 timeout=2 cancelled=1 late_rejected=1",
        dns if dns is not None else dns_line(),
        tcp if tcp is not None else tcp_line(),
        f"WOLFOS_VIRTIO_NET_OK gateway={gateway} pings={pings} datagrams={datagrams} "
        f"replies={replies} batch={batch} rx_frames={rx + TCP_IN} tx_frames={tx + TCP_OUT} answered={answered} "
        f"ignored=0 dropped={dropped} max_tx_in_flight={in_flight} reset=1 bus_master_left=0 "
        "frames_returned=1 unmapped=1",
    ]
    if msix is not None:
        lines.insert(4, msix)
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


def dhcp_line(xid=DHCP_XID, address="10.0.2.15", server="10.0.2.2", netmask="255.255.255.0",
              router="10.0.2.2", dns="10.0.2.3", lease=86400, t1=43200, t2=75600, renewed_at=43200,
              rebound_at=118801, extended=2, sent=4):
    return (f"WOLFOS_VIRTIO_NET_DHCP xid={xid:#010x} address={address} server={server} "
            f"netmask={netmask} router={router} dns={dns} lease={lease} t1={t1} t2={t2} "
            f"renewed_at={renewed_at} rebound_at={rebound_at} extended={extended} sent={sent}")


def dns_line(id=DNS_ID, port=DNS_LOCAL_PORT, name="wolfos.test", server="10.0.2.2:47053",
             address="192.0.2.10", addresses=1, aliases=1, ttl=60):
    return (f"WOLFOS_VIRTIO_NET_DNS id={id:#06x} local_port={port} name={name} server={server} address={address} "
            f"addresses={addresses} aliases={aliases} ttl={ttl}")


def tcp_line(port=TCP_LOCAL_PORT, iss=TCP_ISS, server="10.0.2.2:47012", mss=1460, sent=3000, echoed=3000,
             segments=TCP_OUT, taken=6, dropped=0, retransmitted=0, state="TimeWait"):
    return (f"WOLFOS_VIRTIO_NET_TCP local_port={port} iss={iss:#010x} server={server} mss={mss} sent_bytes={sent} "
            f"echoed_bytes={echoed} segments_sent={segments} segments_taken={taken} dropped={dropped} "
            f"retransmitted={retransmitted} state={state}")


def tcp(src, dst, sport, dport, seq, ack, flags, data=b"", mss=None):
    options = struct.pack("!BBH", 2, 4, mss) if mss else b""
    body = bytearray(struct.pack("!HHIIBBHHH", sport, dport, seq % 2**32, ack % 2**32,
                                 (20 + len(options)) // 4 << 4, flags, 8192, 0, 0) + options + data)
    pseudo = src + dst + struct.pack("!BBH", 0, 6, len(body))
    body[16:18] = struct.pack("!H", checksum(pseudo + bytes(body)))
    return bytes(body)


def tcp_frames(payload=None, echo=None, fin_seq=None):
    """A connection as the kernel and QEMU carry it: handshake, the data in
    MSS-sized segments, the echo, then a FIN each way."""
    payload = tcp_payload() if payload is None else payload
    echo = payload if echo is None else echo
    out = lambda seq, ack, flags, data=b"", mss=None: ethernet(
        GATEWAY_MAC, GUEST_MAC, b"\x08\x00",
        ipv4(GUEST_IP, GATEWAY_IP, 6, tcp(GUEST_IP, GATEWAY_IP, TCP_LOCAL_PORT, TCP_PORT, seq, ack, flags, data, mss)))
    back = lambda seq, ack, flags, data=b"", mss=None: ethernet(
        GUEST_MAC, GATEWAY_MAC, b"\x08\x00",
        ipv4(GATEWAY_IP, GUEST_IP, 6, tcp(GATEWAY_IP, GUEST_IP, TCP_PORT, TCP_LOCAL_PORT, seq, ack, flags, data, mss)))
    iss, irs = TCP_ISS, TCP_IRS
    frames = [out(iss, 0, 0x02, mss=1460), back(irs, iss + 1, 0x12, mss=1460), out(iss + 1, irs + 1, 0x10)]
    for at in range(0, len(payload), 1460):
        frames.append(out(iss + 1 + at, irs + 1, 0x18, payload[at:at + 1460]))
    frames.append(out(iss + 1 + len(payload) if fin_seq is None else fin_seq, irs + 1, 0x11))
    for at in range(0, len(echo), 1460):
        frames.append(back(irs + 1 + at, iss + 2 + len(payload), 0x18, echo[at:at + 1460]))
    frames.append(back(irs + 1 + len(echo), iss + 2 + len(payload), 0x11))
    frames.append(out(iss + 2 + len(payload), irs + 2 + len(echo), 0x10))
    return frames


def checksum(data):
    return 0xFFFF - ones_complement(data) if ones_complement(data) != 0xFFFF else 0


def ethernet(dst, src, kind, payload):
    frame = dst + src + kind + payload
    return frame + b"\0" * max(0, 60 - len(frame))


def arp(op, sha, spa, tha, tpa):
    return b"\x00\x01\x08\x00\x06\x04" + struct.pack("!H", op) + sha + spa + tha + tpa


def ipv4(src, dst, protocol, payload):
    header = bytearray(struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(payload), 1, 0x4000, 64,
                                   protocol, 0, src, dst))
    header[10:12] = struct.pack("!H", checksum(bytes(header)))
    return bytes(header) + payload


def icmp(kind, sequence, data=PING_DATA, identifier=PING_ID):
    body = bytearray(struct.pack("!BBHHH", kind, 0, 0, identifier, sequence) + data)
    body[2:4] = struct.pack("!H", checksum(bytes(body)))
    return bytes(body)


def udp(src, dst, sport, dport, data):
    body = bytearray(struct.pack("!HHHH", sport, dport, 8 + len(data), 0) + data)
    pseudo = src + dst + struct.pack("!BBH", 0, 17, len(body))
    body[6:8] = struct.pack("!H", checksum(pseudo + bytes(body)) or 0xFFFF)
    return bytes(body)


def bootp(op, kind, your=b"\0" * 4, options=b"", xid=DHCP_XID, mac=GUEST_MAC, ciaddr=b"\0" * 4):
    fixed = bytearray(236)
    fixed[0:3] = bytes([op, 1, 6])
    fixed[4:8] = xid.to_bytes(4, "big")
    fixed[12:16] = ciaddr
    fixed[16:20] = your
    fixed[28:34] = mac
    message = bytes(fixed) + COOKIE + bytes([53, 1, kind]) + options + b"\xff"
    return message + b"\0" * max(0, 300 - len(message))


ANY, ALL = b"\0" * 4, b"\xff" * 4
PARAMS = bytes([55, 4, 1, 3, 6, 51])
SERVER_OPTIONS = (bytes([54, 4]) + GATEWAY_IP + bytes([1, 4]) + NETMASK + bytes([3, 4]) + GATEWAY_IP
                  + bytes([6, 4]) + DHCP_DNS + bytes([51, 4, 0, 1, 0x51, 0x80]))


def renewal(mac=GATEWAY_MAC, destination=GATEWAY_IP, options=PARAMS, ciaddr=GUEST_IP, source=GUEST_IP):
    """The guest's DHCPREQUEST extending its lease."""
    message = bootp(1, 3, options=options, ciaddr=ciaddr)
    return ethernet(mac, GUEST_MAC, b"\x08\x00", ipv4(source, destination, 17, udp(source, destination, 68, 67, message)))


def ack():
    return ethernet(BROADCAST, GATEWAY_MAC, b"\x08\x00",
                    ipv4(GATEWAY_IP, ALL, 17, udp(GATEWAY_IP, ALL, 67, 68, bootp(2, 5, GUEST_IP, SERVER_OPTIONS))))


def dhcp_frames(renew=None, rebind=None):
    request = bytes([50, 4]) + GUEST_IP + bytes([54, 4]) + GATEWAY_IP + PARAMS
    return [
        ethernet(BROADCAST, GUEST_MAC, b"\x08\x00", ipv4(ANY, ALL, 17, udp(ANY, ALL, 68, 67, bootp(1, 1, options=PARAMS)))),
        ethernet(BROADCAST, GATEWAY_MAC, b"\x08\x00",
                 ipv4(GATEWAY_IP, ALL, 17, udp(GATEWAY_IP, ALL, 67, 68, bootp(2, 2, GUEST_IP, SERVER_OPTIONS)))),
        ethernet(BROADCAST, GUEST_MAC, b"\x08\x00", ipv4(ANY, ALL, 17, udp(ANY, ALL, 68, 67, bootp(1, 3, options=request)))),
        ack(),
        renewal() if renew is None else renew,
        ack(),
        renewal(mac=BROADCAST, destination=ALL) if rebind is None else rebind,
        ack(),
    ]


D = len(dhcp_frames())


def exchange():
    """The frames of a good run, in capture order."""
    frames = dhcp_frames() + [
        ethernet(BROADCAST, GUEST_MAC, b"\x08\x06", arp(1, GUEST_MAC, GUEST_IP, b"\0" * 6, GATEWAY_IP)),
        ethernet(GUEST_MAC, GATEWAY_MAC, b"\x08\x06", arp(2, GATEWAY_MAC, GATEWAY_IP, GUEST_MAC, GUEST_IP)),
    ]
    for n in range(1, PINGS + 1):
        frames.append(ethernet(GATEWAY_MAC, GUEST_MAC, b"\x08\x00", ipv4(GUEST_IP, GATEWAY_IP, 1, icmp(8, n))))
        frames.append(ethernet(GUEST_MAC, GATEWAY_MAC, b"\x08\x00", ipv4(GATEWAY_IP, GUEST_IP, 1, icmp(0, n))))
    for n in range(DATAGRAMS):
        frames.append(ethernet(GATEWAY_MAC, GUEST_MAC, b"\x08\x00",
                               ipv4(GUEST_IP, GATEWAY_IP, 17, udp(GUEST_IP, GATEWAY_IP, LOCAL_PORT, ECHO_PORT, request(n)))))
        frames.append(ethernet(GUEST_MAC, GATEWAY_MAC, b"\x08\x00",
                               ipv4(GATEWAY_IP, GUEST_IP, 17, udp(GATEWAY_IP, GUEST_IP, ECHO_PORT, LOCAL_PORT, reply(n)))))
    frames += tcp_frames()
    for _, src, dst, sport, dport, data in timed_packets(DNS_ID, DNS_LOCAL_PORT):
        macs = (GATEWAY_MAC, GUEST_MAC) if src == GUEST_IP else (GUEST_MAC, GATEWAY_MAC)
        frames.append(ethernet(*macs, b"\x08\x00", ipv4(src, dst, 17, udp(src, dst, sport, dport, data))))
    frames += dns_frames()
    return frames


def dns_frames(query=None, answer=None):
    query = dns_query(DNS_ID) if query is None else query
    answer = dns_response(dns_query(DNS_ID)) if answer is None else answer
    return [
        ethernet(GATEWAY_MAC, GUEST_MAC, b"\x08\x00",
                 ipv4(GUEST_IP, GATEWAY_IP, 17, udp(GUEST_IP, GATEWAY_IP, DNS_LOCAL_PORT, DNS_PORT, query))),
        ethernet(GUEST_MAC, GATEWAY_MAC, b"\x08\x00",
                 ipv4(GATEWAY_IP, GUEST_IP, 17, udp(GATEWAY_IP, GUEST_IP, DNS_PORT, DNS_LOCAL_PORT, answer))),
    ]


def pcap(frames):
    out = struct.pack("<IHHiIII", 0xA1B2C3D4, 2, 4, 0, 0, 65535, 1)
    for frame in frames:
        out += struct.pack("<IIII", 0, 0, len(frame), len(frame)) + frame
    return out


COUNTS = {"rx": 36 + TCP_IN, "tx": 39 + TCP_OUT, "answered": 0, "entropy": "rdseed", "fallback": "rdrand",
          "fallbacks": 0, "xid": DHCP_XID, "dns_id": DNS_ID, "dns_port": DNS_LOCAL_PORT,
          "tcp_port": TCP_LOCAL_PORT, "tcp_iss": TCP_ISS, "tcp_segments": TCP_OUT, "tcp_retransmitted": 0}
RECEIVED = [request(n) for n in range(DATAGRAMS)]
QUERIES = [dns_query(DNS_ID)]


class EvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output)[0])

    def test_good_log(self):
        problem, counts = check_evidence(log())
        self.assertIsNone(problem)
        self.assertEqual(counts, COUNTS)
        self.assertIsNone(check_evidence(log(rx=37, tx=40, answered=1))[0])

    def test_device_and_features(self):
        self.rejected(log(device="0x1000"))
        self.rejected(log(mac="52:54:00:12:34:57"))
        self.rejected(log(offered="0x0000000079bf8064"))
        self.rejected(log(offered="0x0000000379bf8064"))
        self.rejected(log(accepted="0x0000000100010020"))
        self.rejected(log(queues=1))
        self.rejected(log(size=16))

    def test_exchange_counts(self):
        self.rejected(log(gateway="52:55:0a:00:02:03"))
        self.rejected(log(pings=3))
        self.rejected(log(replies=23))
        self.rejected(log(datagrams=23))
        self.rejected(log(batch=1))
        self.rejected(log(tx=40))
        self.rejected(log(tx=38))
        self.rejected(log(rx=35))
        self.rejected(log(dropped=1))
        self.rejected(log(in_flight=0))
        self.rejected(log(in_flight=5))

    def test_dhcp_line(self):
        self.rejected(log(dhcp=""))
        self.rejected(log(dhcp=dhcp_line() + "\n" + dhcp_line()))
        self.rejected(log(dhcp=dhcp_line(address="10.0.2.16")))
        self.rejected(log(dhcp=dhcp_line(server="10.0.2.3")))
        self.rejected(log(dhcp=dhcp_line(netmask="none")))
        self.rejected(log(dhcp=dhcp_line(router="none")))
        self.rejected(log(dhcp=dhcp_line(dns="10.0.2.2")))
        self.rejected(log(dhcp=dhcp_line(lease=3600)))
        self.rejected(log(dhcp=dhcp_line(sent=3), tx=38))
        self.rejected(log(dhcp=dhcp_line(sent=5), tx=40))
        self.rejected(log(dhcp=dhcp_line(t1=86400)))
        self.rejected(log(dhcp=dhcp_line(t2=75601)))
        self.rejected(log(dhcp=dhcp_line(renewed_at=0)))
        self.rejected(log(dhcp=dhcp_line(rebound_at=118800)))
        self.rejected(log(dhcp=dhcp_line(extended=1)))
        self.rejected(log(dhcp=dhcp_line().replace(" t1=43200", "")))
        # Out of order: the lease line after the OK line.
        lines = log().splitlines()
        lines[4], lines[5] = lines[5], lines[4]
        self.rejected("\n".join(lines) + "\n")

    def test_timed_proof_is_required_once(self):
        good = log()
        marker = next(line for line in good.splitlines() if line.startswith("WOLFOS_DNS_TIMED"))
        self.rejected(good.replace(marker, ""))
        self.rejected(good + marker + "\n")
        for field in ("retry=2", "timeout=2", "cancelled=1", "late_rejected=1", "clock=hpet"):
            self.rejected(good.replace(field, "invalid"))

    def test_dns_line(self):
        self.rejected(log(dns=""))
        self.rejected(log(dns=dns_line() + "\n" + dns_line()))
        self.rejected(log(dns=dns_line(name="wolfos.example")))
        self.rejected(log(dns=dns_line(server="10.0.2.3:53")))
        self.rejected(log(dns=dns_line(address="192.0.2.11")))
        self.rejected(log(dns=dns_line(addresses=2)))
        self.rejected(log(dns=dns_line(aliases=0)))
        self.rejected(log(dns=dns_line(ttl=300)))
        # The answer line after the OK line.
        lines = log().splitlines()
        lines[5], lines[6] = lines[6], lines[5]
        self.rejected("\n".join(lines) + "\n")
        # The source port must come from the dynamic range.
        self.rejected(log(dns=dns_line(port=40053)))
        self.rejected(log(dns=dns_line(port=DNS_PORT_LOW - 1)))
        self.rejected(log(dns=dns_line(port=DNS_PORT_HIGH + 1)))
        self.rejected(log(dns=dns_line().replace(f" local_port={DNS_LOCAL_PORT}", "")))
        for port in (DNS_PORT_LOW, DNS_PORT_HIGH):
            problem, counts = check_evidence(log(dns=dns_line(port=port)))
            self.assertIsNone(problem)
            self.assertEqual(counts["dns_port"], port)

    def test_entropy_line(self):
        rdrand = "WOLFOS_ENTROPY source=rdrand fallback=none self_test=8 seeded_bits=256 fallbacks=0"
        problem, counts = check_evidence(log(entropy=rdrand))
        self.assertIsNone(problem)
        self.assertEqual((counts["entropy"], counts["fallback"]), ("rdrand", "none"))
        # RDSEED that ran dry for some draws, with or without a fallback.
        for fallbacks in (1, 16):
            problem, counts = check_evidence(log(entropy=ENTROPY.replace("fallbacks=0", f"fallbacks={fallbacks}")))
            self.assertIsNone(problem)
        self.assertIsNone(check_evidence(log(entropy=ENTROPY.replace("fallback=rdrand", "fallback=none")))[0])
        self.rejected(log(entropy=ENTROPY.replace("fallbacks=0", "fallbacks=17")))
        self.rejected(log(entropy=ENTROPY.replace("fallback=rdrand", "fallback=none").replace("fallbacks=0", "fallbacks=1")))
        self.rejected(log(entropy=rdrand.replace("fallback=none", "fallback=rdrand")))
        self.rejected(log(entropy=rdrand.replace("fallbacks=0", "fallbacks=1")))
        self.rejected(log(entropy=ENTROPY.replace(" fallbacks=0", "")))
        self.rejected(log(entropy=ENTROPY.replace("fallback=rdrand", "fallback=rdseed")))
        self.rejected(log(entropy=""))
        self.rejected(log(entropy=ENTROPY + "\n" + ENTROPY))
        self.rejected(log(entropy=ENTROPY.replace("rdseed", "rdtsc")))
        self.rejected(log(entropy=ENTROPY.replace("self_test=8", "self_test=7")))
        self.rejected(log(entropy=ENTROPY.replace("seeded_bits=256", "seeded_bits=128")))
        # Seeded after the device was touched.
        lines = log().splitlines()
        lines[1], lines[2] = lines[2], lines[1]
        self.rejected("\n".join(lines) + "\n")

    def test_drawn_values_are_read_from_the_lines(self):
        problem, counts = check_evidence(log(dhcp=dhcp_line(xid=0x01020304), dns=dns_line(id=0xBEEF, port=60000)))
        self.assertIsNone(problem)
        self.assertEqual((counts["xid"], counts["dns_id"], counts["dns_port"]), (0x01020304, 0xBEEF, 60000))

    def test_markers_and_order(self):
        self.rejected(log(boot=False))
        self.rejected(log(extra="WOLFOS_VIRTIO_NET_ERROR reason=x"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log() + log())


def msix_line(table=3, rx=27, tx=21, eoi=48, wakeups=40, spurious=0, restored=1):
    return (
        f"WOLFOS_VIRTIO_NET_MSIX table_size={table} entries=2 rx_vector=0x46 tx_vector=0x47 "
        f"config_vector=none apic=0 rx_messages={rx} tx_messages={tx} eoi={eoi} "
        f"wakeups={wakeups} spurious={spurious} pending_after=0 lapic_idle=1 restored={restored}"
    )


class MsixTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output, msix=True)[0])

    def test_good_msix_log(self):
        problem, counts = check_evidence(log(msix=msix_line()), msix=True)
        self.assertIsNone(problem)
        self.assertEqual(counts, COUNTS)

    def test_msix_line_required_only_in_its_flavor(self):
        self.rejected(log())
        self.assertIsNotNone(check_evidence(log(msix=msix_line()))[0])

    def test_msix_counts(self):
        self.rejected(log(msix=msix_line(table=1)))
        self.rejected(log(msix=msix_line(rx=0, eoi=21)))
        self.rejected(log(msix=msix_line(tx=0, eoi=27)))
        self.rejected(log(msix=msix_line(eoi=47)))
        self.rejected(log(msix=msix_line(wakeups=0)))
        self.rejected(log(msix=msix_line(wakeups=49)))
        self.rejected(log(msix=msix_line(spurious=1)))
        self.rejected(log(msix=msix_line(restored=0)))

    def test_msix_line_order(self):
        output = log(msix=msix_line())
        lines = output.splitlines()
        moved = "\n".join(lines[:2] + [lines[4]] + lines[2:4] + lines[5:]) + "\n"
        self.rejected(moved)
        self.rejected(log(msix=msix_line(), extra=msix_line()))


class TcpTests(unittest.TestCase):
    def check(self, tcp=None, counts=COUNTS, tcp_received=None):
        frames = exchange()
        if tcp is not None:
            start = D + 2 + 2 * PINGS + 2 * DATAGRAMS
            frames[start:start + TCP_OUT + TCP_IN] = tcp
        tcp_received = [tcp_payload()] if tcp_received is None else tcp_received
        return check_capture(frames_from_pcap(pcap(frames)), counts, RECEIVED, QUERIES, tcp_received)

    def test_the_line(self):
        rejected = lambda **change: self.assertIsNotNone(check_evidence(log(tcp=tcp_line(**change)))[0])
        rejected(port=40000)
        rejected(port=DNS_LOCAL_PORT)
        rejected(server="10.0.2.2:47013")
        rejected(mss=536)
        rejected(sent=2999)
        rejected(echoed=1460)
        rejected(state="FinWait2")
        rejected(segments=TCP_OUT + 1)
        self.assertIsNotNone(check_evidence(log(tcp=""))[0])
        lines = log().splitlines()
        tcp = next(n for n, line in enumerate(lines) if "_TCP " in line)
        lines[tcp], lines[tcp + 1] = lines[tcp + 1], lines[tcp]
        self.assertIsNotNone(check_evidence("\n".join(lines) + "\n")[0])

    def test_good_connection(self):
        self.assertIsNone(self.check())

    def test_the_bytes_both_ways(self):
        wrong = bytearray(tcp_payload())
        wrong[2000] ^= 1
        self.assertIsNotNone(self.check(tcp_frames(payload=bytes(wrong))))
        self.assertIsNotNone(self.check(tcp_frames(echo=bytes(wrong))))
        self.assertIsNotNone(self.check(tcp_received=[tcp_payload()[:1460]]))
        self.assertIsNotNone(self.check(tcp_received=[tcp_payload(), tcp_payload()]))

    def test_sequence_numbers_and_flags(self):
        self.assertIsNotNone(self.check(counts=dict(COUNTS, tcp_iss=TCP_ISS + 1)))
        self.assertIsNotNone(self.check(counts=dict(COUNTS, tcp_port=TCP_LOCAL_PORT + 1)))
        self.assertIsNotNone(self.check(tcp_frames(fin_seq=TCP_ISS + 1 + TCP_BYTES + 1)))
        frames = tcp_frames()
        # No FIN from the server.
        del frames[-2]
        self.assertIsNotNone(self.check(frames, counts=dict(COUNTS, rx=COUNTS["rx"] - 1)))
        # A damaged checksum.
        frames = tcp_frames()
        damaged = bytearray(frames[3])
        damaged[-1] ^= 1
        frames[3] = bytes(damaged)
        self.assertIsNotNone(self.check(frames))


class CaptureTests(unittest.TestCase):
    def check(self, frames, counts=COUNTS, received=RECEIVED, queries=QUERIES, tcp_received=None):
        tcp_received = [tcp_payload()] if tcp_received is None else tcp_received
        return check_capture(frames_from_pcap(pcap(frames)), counts, received, queries, tcp_received)

    def test_good_capture(self):
        self.assertIsNone(self.check(exchange()))

    def test_counts_must_match(self):
        self.assertIsNotNone(self.check(exchange()[:-1]))
        self.assertIsNotNone(self.check(exchange(), dict(COUNTS, rx=36 + TCP_IN, tx=40 + TCP_OUT)))
        frames = exchange()
        del frames[D + 2]
        self.assertIsNotNone(self.check(frames))

    def test_bad_checksums_are_caught(self):
        frames = exchange()
        bad = bytearray(frames[-2])
        bad[14 + 20 + 9] ^= 0x20  # a byte of the datagram's data
        frames[-2] = bytes(bad)
        self.assertIsNotNone(self.check(frames))
        frames = exchange()
        bad = bytearray(frames[D + 2])
        bad[14 + 8] = 63  # TTL changed without fixing the header checksum
        frames[D + 2] = bytes(bad)
        self.assertIsNotNone(self.check(frames))

    def test_order_and_content(self):
        frames = exchange()
        frames[D], frames[D + 2] = frames[D + 2], frames[D]
        self.assertIsNotNone(self.check(frames))
        self.assertIsNotNone(self.check(exchange(), received=RECEIVED[1:]))
        self.assertIsNotNone(self.check(exchange(), received=RECEIVED[::-1]))

    def test_dhcp_capture(self):
        frames = exchange()
        self.assertIsNotNone(self.check(frames[1:], dict(COUNTS, rx=36 + TCP_IN, tx=38 + TCP_OUT)))
        # The ACK before the OFFER, or a second OFFER.
        swapped = list(frames)
        swapped[1], swapped[3] = swapped[3], swapped[1]
        self.assertIsNotNone(self.check(swapped))
        twice = list(frames)
        twice[3] = frames[1]
        self.assertIsNotNone(self.check(twice))
        # The request without the server identifier, or with another xid.
        from test_qemu_virtio_net_smoke import bootp
        for message in (bootp(1, 3, options=bytes([50, 4]) + GUEST_IP),
                        bootp(1, 3, options=bytes([50, 4]) + GUEST_IP + bytes([54, 4]) + GATEWAY_IP, xid=1)):
            bad = list(frames)
            bad[2] = ethernet(BROADCAST, GUEST_MAC, b"\x08\x00",
                              ipv4(ANY, ALL, 17, udp(ANY, ALL, 68, 67, message)))
            self.assertIsNotNone(self.check(bad))
        # A discover sent to the gateway's MAC instead of broadcast.
        bad = list(frames)
        bad[0] = GATEWAY_MAC + frames[0][6:]
        self.assertIsNotNone(self.check(bad))

    def test_renewal_and_rebinding_capture(self):
        self.assertIsNone(self.check(exchange()))
        rebind = renewal(mac=BROADCAST, destination=ALL)
        bad_renewals = [
            # Broadcast, as only the rebinding may be.
            renewal(mac=BROADCAST, destination=ALL),
            # To the gateway's address but not its MAC, or the other way.
            renewal(mac=BROADCAST),
            renewal(destination=ALL),
            # From 0.0.0.0, without ciaddr, or naming the address and server
            # as only a request for an offer does.
            renewal(source=ANY),
            renewal(ciaddr=ANY),
            renewal(options=bytes([50, 4]) + GUEST_IP + PARAMS),
            renewal(options=bytes([54, 4]) + GATEWAY_IP + PARAMS),
        ]
        for renew in bad_renewals:
            self.assertIsNotNone(self.check(dhcp_frames(renew=renew) + exchange()[D:]))
        for rebind in (renewal(), renewal(mac=BROADCAST), renewal(mac=BROADCAST, destination=ALL, ciaddr=ANY)):
            self.assertIsNotNone(self.check(dhcp_frames(rebind=rebind) + exchange()[D:]))
        # A renewal or rebinding QEMU did not answer.
        frames = exchange()
        del frames[D - 1]
        self.assertIsNotNone(self.check(frames, dict(COUNTS, rx=35 + TCP_IN, tx=39 + TCP_OUT)))
        frames = exchange()
        del frames[5]
        self.assertIsNotNone(self.check(frames, dict(COUNTS, rx=35 + TCP_IN, tx=39 + TCP_OUT)))
        # The rebinding sent before the renewal was answered.
        frames = exchange()
        frames[5], frames[6] = frames[6], frames[5]
        self.assertIsNotNone(self.check(frames))
        # Only three DHCP messages from the guest.
        frames = exchange()
        del frames[D - 2:D]
        self.assertIsNotNone(self.check(frames, dict(COUNTS, rx=35 + TCP_IN, tx=38 + TCP_OUT)))

    def test_capture_must_use_the_drawn_values(self):
        # A capture is checked against the values the kernel's lines name: the
        # same frames with any other xid, DNS id or source port are refused.
        good = exchange()
        self.assertIsNone(self.check(good))
        self.assertIsNotNone(self.check(good, dict(COUNTS, xid=DHCP_XID + 1)))
        self.assertIsNotNone(self.check(good, dict(COUNTS, dns_id=DNS_ID ^ 1)))
        self.assertIsNotNone(self.check(good, dict(COUNTS, dns_port=DNS_LOCAL_PORT + 1)))
        # Every DHCP message, the guest's and QEMU's, carries the line's xid.
        for index in range(D):
            frames = list(good)
            bad = bytearray(frames[index])
            bad[14 + 20 + 8 + 7] ^= 1  # last byte of the xid
            # Fix the UDP checksum so only the xid is wrong.
            body = bytes(bad[14 + 20:])
            source, destination = bytes(bad[14 + 12:14 + 16]), bytes(bad[14 + 16:14 + 20])
            body = body[:6] + b"\0\0" + body[8:]
            length = struct.unpack("!H", body[4:6])[0]
            pseudo = source + destination + struct.pack("!BBH", 0, 17, length)
            bad[14 + 20 + 6:14 + 20 + 8] = struct.pack("!H", checksum(pseudo + body[:length]) or 0xFFFF)
            frames[index] = bytes(bad)
            self.assertIsNotNone(self.check(frames), index)

    def test_missing_answers(self):
        frames = [f for f in exchange() if not (f[6:12] == GATEWAY_MAC and f[12:14] == b"\x08\x06")]
        self.assertIsNotNone(self.check(frames, dict(COUNTS, rx=35 + TCP_IN, tx=39 + TCP_OUT)))

    def test_timed_wire_counts_and_port_wrap(self):
        packets = list(timed_packets(65535, 65535))
        self.assertEqual([p[3:5] for p in packets], [
            (49152, 47054), (49152, 47054), (47054, 49152),
            (49153, 47054), (49153, 47054), (49154, 47054), (47054, 49154)])
        self.assertEqual([int.from_bytes(p[5][:2], "big") for p in packets], [0, 0, 0, 1, 1, 2, 2])
        self.assertEqual(packets[2][5][-4:], bytes([192, 0, 2, 42]))

    def test_cannot_reverse_or_substitute_dns_packets(self):
        for left, right in [(-2, -1), (-4, -3), (-8, -7), (-6, -4)]:
            frames = exchange()
            frames[left], frames[right] = frames[right], frames[left]
            self.assertIsNotNone(self.check(frames))
        frames = exchange()
        frames[-8] = frames[-6]
        self.assertIsNotNone(self.check(frames))

    def test_dns_capture(self):
        good = exchange()
        # The responder saw nothing, or two queries.
        self.assertIsNotNone(self.check(good, queries=[]))
        self.assertIsNotNone(self.check(good, queries=QUERIES * 2))
        # Another id, or the answer missing.
        other = dns_query(DNS_ID)[:1] + b"\x45" + dns_query(DNS_ID)[2:]
        self.assertIsNotNone(self.check(good[:-2] + dns_frames(query=other)))
        self.assertIsNotNone(self.check(good[:-1], dict(COUNTS, rx=35 + TCP_IN, tx=39 + TCP_OUT)))
        # An answer that is not the responder's.
        wrong = dns_response(dns_query(DNS_ID))[:-1] + b"\x0b"
        self.assertIsNotNone(self.check(good[:-2] + dns_frames(answer=wrong)))
        # The query before the datagrams.
        moved = good[:-2]
        moved.insert(D + 10, good[-2])
        moved.append(good[-1])
        self.assertIsNotNone(self.check(moved))

    def test_responder_answers_only_the_query(self):
        answer = dns_response(dns_query(DNS_ID))
        self.assertEqual(answer[:2], dns_query(DNS_ID)[:2])
        self.assertEqual(answer[-4:], bytes([192, 0, 2, 10]))
        self.assertIsNone(dns_response(dns_query(DNS_ID)[:-1]))
        self.assertIsNone(dns_response(dns_query(DNS_ID)[:-4] + b"\x00\x1c\x00\x01"))
        self.assertIsNone(dns_response(dns_query(DNS_ID)[:2] + b"\x81\x00" + dns_query(DNS_ID)[4:]))

    def test_bad_pcap(self):
        with self.assertRaises(ValueError):
            frames_from_pcap(b"\0" * 24)
        with self.assertRaises(ValueError):
            frames_from_pcap(pcap(exchange())[:-1])


if __name__ == "__main__":
    unittest.main()
