#!/usr/bin/env python3
import struct
import unittest

from qemu_virtio_net_smoke import (
    BROADCAST, DATAGRAMS, ECHO_PORT, GATEWAY_IP, GATEWAY_MAC, GUEST_IP, GUEST_MAC, LOCAL_PORT,
    PING_DATA, PING_ID, PINGS, check_capture, check_evidence, frames_from_pcap, ones_complement,
    reply, request,
)


def log(device="0x1041", mac="52:54:00:12:34:56", offered="0x0000000179bf8064",
        accepted="0x0000000100000020", queues=3, size=8, gateway="52:55:0a:00:02:02",
        pings=4, datagrams=24, replies=24, batch=4, rx=29, tx=29, answered=0, dropped=0,
        in_flight=2, boot=True, extra="", msix=None):
    lines = [
        "WOLFOS_SMP_OK cpus=2",
        f"WOLFOS_VIRTIO_NET_BEGIN bdf=00:02.0 vendor=0x1af4 device={device} bar=4 "
        "base=0xfebf0000 common=0x0 notify=0x3000 multiplier=4 isr=0x1000 config=0x2000 "
        "bus_master_was_on=0",
        f"WOLFOS_VIRTIO_NET_DEVICE mac={mac} features_offered={offered} "
        f"features_accepted={accepted} num_queues={queues} rx_max=256 tx_max=256 "
        f"queue_size={size}",
        f"WOLFOS_VIRTIO_NET_OK gateway={gateway} pings={pings} datagrams={datagrams} "
        f"replies={replies} batch={batch} rx_frames={rx} tx_frames={tx} answered={answered} "
        f"ignored=0 dropped={dropped} max_tx_in_flight={in_flight} reset=1 bus_master_left=0 "
        "frames_returned=1 unmapped=1",
    ]
    if msix is not None:
        lines.insert(3, msix)
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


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


def exchange():
    """The frames of a good run, in capture order."""
    frames = [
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
    return frames


def pcap(frames):
    out = struct.pack("<IHHiIII", 0xA1B2C3D4, 2, 4, 0, 0, 65535, 1)
    for frame in frames:
        out += struct.pack("<IIII", 0, 0, len(frame), len(frame)) + frame
    return out


COUNTS = {"rx": 29, "tx": 29, "answered": 0}
RECEIVED = [request(n) for n in range(DATAGRAMS)]


class EvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output)[0])

    def test_good_log(self):
        problem, counts = check_evidence(log())
        self.assertIsNone(problem)
        self.assertEqual(counts, COUNTS)
        self.assertIsNone(check_evidence(log(rx=30, tx=30, answered=1))[0])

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
        self.rejected(log(tx=30))
        self.rejected(log(rx=23, tx=29))
        self.rejected(log(dropped=1))
        self.rejected(log(in_flight=0))
        self.rejected(log(in_flight=5))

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
        moved = "\n".join(lines[:1] + [lines[3]] + lines[1:3] + lines[4:]) + "\n"
        self.rejected(moved)
        self.rejected(log(msix=msix_line(), extra=msix_line()))


class CaptureTests(unittest.TestCase):
    def check(self, frames, counts=COUNTS, received=RECEIVED):
        return check_capture(frames_from_pcap(pcap(frames)), counts, received)

    def test_good_capture(self):
        self.assertIsNone(self.check(exchange()))

    def test_counts_must_match(self):
        self.assertIsNotNone(self.check(exchange()[:-1]))
        self.assertIsNotNone(self.check(exchange(), {"rx": 29, "tx": 30, "answered": 0}))
        frames = exchange()
        del frames[2]
        self.assertIsNotNone(self.check(frames))

    def test_bad_checksums_are_caught(self):
        frames = exchange()
        bad = bytearray(frames[-2])
        bad[14 + 20 + 9] ^= 0x20  # a byte of the datagram's data
        frames[-2] = bytes(bad)
        self.assertIsNotNone(self.check(frames))
        frames = exchange()
        bad = bytearray(frames[2])
        bad[14 + 8] = 63  # TTL changed without fixing the header checksum
        frames[2] = bytes(bad)
        self.assertIsNotNone(self.check(frames))

    def test_order_and_content(self):
        frames = exchange()
        frames[0], frames[2] = frames[2], frames[0]
        self.assertIsNotNone(self.check(frames))
        self.assertIsNotNone(self.check(exchange(), received=RECEIVED[1:]))
        self.assertIsNotNone(self.check(exchange(), received=RECEIVED[::-1]))

    def test_missing_answers(self):
        frames = [f for f in exchange() if not (f[6:12] == GATEWAY_MAC and f[12:14] == b"\x08\x06")]
        self.assertIsNotNone(self.check(frames, {"rx": 28, "tx": 29, "answered": 0}))

    def test_bad_pcap(self):
        with self.assertRaises(ValueError):
            frames_from_pcap(b"\0" * 24)
        with self.assertRaises(ValueError):
            frames_from_pcap(pcap(exchange())[:-1])


if __name__ == "__main__":
    unittest.main()
