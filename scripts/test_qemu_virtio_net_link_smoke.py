#!/usr/bin/env python3
import struct
import unittest

from qemu_virtio_net_link_smoke import AFTER, DOWN, PINGS, check_capture, check_output
from qemu_virtio_net_smoke import GATEWAY_IP, GATEWAY_MAC, GUEST_IP, GUEST_MAC, PING_ID, ones_complement

# The lines QEMU 8.2 gave.
REAL = [
    "WOLFOS_VIRTIO_NET_LINK stage=down",
    "WOLFOS_VIRTIO_NET_LINK stage=up",
    "WOLFOS_VIRTIO_NET_LINK_OK down_seen=1 up_seen=1 sent_while_down=3 answered_while_down=0 lease_confirmed=1 address=10.0.2.15 answered_after=1",
    "WOLFOS_VIRTIO_NET_DEVICE mac=52:54:00:12:34:56 features_offered=0x0000010130bf8024 features_accepted=0x0000000100010020 num_queues=3 rx_max=256 tx_max=256 queue_size=8",
    "WOLFOS_VIRTIO_NET_OK gateway=52:55:0a:00:02:02 pings=4 datagrams=24 replies=24 batch=4 rx_frames=46 tx_frames=52 answered=0 ignored=1 dropped=0 max_tx_in_flight=4 reset=1 bus_master_left=0 frames_returned=1 unmapped=1",
]


def log(change=None, drop=None):
    lines = list(REAL)
    if change:
        lines = [line.replace(*change) for line in lines]
    if drop:
        lines = [line for line in lines if not line.startswith(drop)]
    return "\n".join(lines) + "\n"


def ipv4(source, destination, protocol, payload):
    header = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(payload), 0, 0, 64, protocol, 0, source, destination)
    checksum = 0xFFFF - ones_complement(header)
    header = header[:10] + struct.pack("!H", checksum) + header[12:]
    return header + payload


def ping(kind, sequence):
    body = struct.pack("!BBHHH", kind, 0, 0, PING_ID, sequence) + b"x"
    body = body[:2] + struct.pack("!H", 0xFFFF - ones_complement(body)) + body[4:]
    source, destination = (GUEST_IP, GATEWAY_IP) if kind == 8 else (GATEWAY_IP, GUEST_IP)
    to, by = (GATEWAY_MAC, GUEST_MAC) if kind == 8 else (GUEST_MAC, GATEWAY_MAC)
    return to + by + b"\x08\x00" + ipv4(source, destination, 1, body)


def dhcp(op, kind, your=bytes(4), ciaddr=bytes(4), options=b""):
    data = bytearray(240)
    data[0:3] = bytes([op, 1, 6])
    data[12:16], data[16:20], data[28:34] = ciaddr, your, GUEST_MAC
    data[236:240] = bytes([99, 130, 83, 99])
    data += bytes([53, 1, kind]) + options + b"\xff"
    ports = (68, 67) if op == 1 else (67, 68)
    udp = struct.pack("!HHHH", *ports, 8 + len(data), 0) + data
    source, destination = (bytes(4), b"\xff" * 4) if op == 1 else (GATEWAY_IP, b"\xff" * 4)
    return b"\xff" * 6 + (GUEST_MAC if op == 1 else GATEWAY_MAC) + b"\x08\x00" + ipv4(source, destination, 17, udp)


CONFIRM = dhcp(1, 3, options=bytes([50, 4]) + GUEST_IP)
ACK = dhcp(2, 5, your=GUEST_IP)
GOOD = [ping(8, PINGS), ping(0, PINGS), CONFIRM, ACK, ping(8, AFTER), ping(0, AFTER)]


class LinkTests(unittest.TestCase):
    def test_the_real_log(self):
        self.assertIsNone(check_output(log(), 33))

    def test_every_link_fact_is_required(self):
        for change in (("answered_while_down=0", "answered_while_down=1"), ("lease_confirmed=1", "lease_confirmed=0"),
                       ("features_accepted=0x0000000100010020", "features_accepted=0x0000000100000020"),
                       ("stage=up", "stage=down"), ("pings=4", "pings=3")):
            self.assertIsNotNone(check_output(log(change), 33), msg=change)
        self.assertIsNotNone(check_output(log(drop="WOLFOS_VIRTIO_NET_LINK_OK"), 33))
        self.assertIsNotNone(check_output(log(), 1))

    def test_the_capture(self):
        self.assertIsNone(check_capture(GOOD))
        # A ping that went out while the link was down.
        self.assertIsNotNone(check_capture(GOOD[:2] + [ping(8, DOWN[0])] + GOOD[2:]))
        # No confirmation, or one that names a server or the old address.
        self.assertIsNotNone(check_capture(GOOD[:2] + GOOD[4:]))
        named = dhcp(1, 3, options=bytes([50, 4]) + GUEST_IP + bytes([54, 4]) + GATEWAY_IP)
        self.assertIsNotNone(check_capture(GOOD[:2] + [named, ACK] + GOOD[4:]))
        rebinding = dhcp(1, 3, ciaddr=GUEST_IP)
        self.assertIsNotNone(check_capture(GOOD[:2] + [rebinding, ACK] + GOOD[4:]))
        # The last ping before the lease was confirmed.
        self.assertIsNotNone(check_capture(GOOD[:2] + [ping(8, AFTER), CONFIRM, ACK, ping(0, AFTER)]))


if __name__ == "__main__":
    unittest.main()
