#!/usr/bin/env python3
"""The desktop network proof's checks refuse what they must, and the network
made for it (`wolfos_lan.py`) behaves as it says."""
from pathlib import Path
import socket
import struct
import tempfile
import unittest

import e1000e_desktop_smoke as smoke
import wolfos_lan as lan
from qemu_virtio_net_smoke import GUEST_IP, classify, dhcp_message

# The lines QEMU 8.2.2 gave on the network made here.
GOOD = """WOLFOS_E1000E_IOMMU_BEGIN bdf=00:02.0 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=1 fault_records=1
WOLFOS_NET_LINK up=1
WOLFOS_NET_ONLINE address=10.0.2.15 seconds=86400
WOLFOS_NET_CONSENT pid=1 allowed=1
WOLFOS_APP_SAVED pid=1 path=data/fetch/last bytes=30000
WOLFOS_APP_EXIT name=fetch pid=1 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=1055 ticks=1 frames_freed=8 pmm_no_leak=1
WOLFOS_NET_CONSENT pid=2 allowed=1
WOLFOS_APP_EXIT name=ask pid=2 exit=4 cpl3=1 own_cr3=1 preemptive=1 syscalls=59 ticks=0 frames_freed=9 pmm_no_leak=1
WOLFOS_DESKTOP_HALT
WOLFOS_NET_DESKTOP_OK received=41 sent=41 dropped=3 refused=0 leases=1 links_lost=0
WOLFOS_E1000E_DEVICE mac=52:54:00:12:34:56 speed=1000 full_duplex=1 rx_descriptors=16 tx_descriptors=8
WOLFOS_E1000E_IOMMU_DRIVER_OK controller_was_enabled=0 mapped=14 read_only=2 write_only=10 read_write=2 faults_during_io=0
WOLFOS_E1000E_IOMMU_OK bdf=00:02.0 sid=0x0010 canary=0x84000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x400000d000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=14 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1
WOLFOS_E1000E_IOMMU_ISOLATION bdf=00:02.0 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=14 iotlb_register=14 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0
"""


class OutputTests(unittest.TestCase):
    def rejected(self, output, leases=1, links_lost=0):
        self.assertIsNotNone(smoke.check_output(output, leases, links_lost))

    def test_the_real_log(self):
        self.assertIsNone(smoke.check_output(GOOD, 1, 0))

    def test_every_change_that_matters_is_refused(self):
        self.rejected(GOOD, leases=2)
        self.rejected(GOOD, links_lost=1)
        for old, new in (("WOLFOS_NET_DESKTOP_OK", "WOLFOS_NET_DESKTOP"), ("pmm_no_leak=1", "pmm_no_leak=0"),
                         ("faults_during_io=0", "faults_during_io=1"), ("bypass_fault=1", "bypass_fault=0"),
                         ("revoke_fault=1", "revoke_fault=0"), ("after_permits=0", "after_permits=1")):
            self.assertIn(old, GOOD)
            self.rejected(GOOD.replace(old, new, 1))
        for marker in smoke.FORBIDDEN:
            self.rejected(GOOD + marker + "\n")
        online = next(row for row in GOOD.splitlines() if row.startswith("WOLFOS_NET_ONLINE "))
        self.rejected(GOOD + online + "\n")


class Guest:
    """What the kernel does, as far as these tests need it."""
    MAC = smoke.GUEST_MAC

    def __init__(self, net):
        self.net, self.sent = net, []
        net.send = self.sent.append

    def ip(self, protocol, target, payload):
        frame = lan.ipv4(GUEST_IP, target, protocol, payload)
        self.net.frame(lan.ROUTER_MAC + self.MAC + frame[12:])
        taken, self.sent[:] = [classify(frame) for frame in self.sent], []
        return taken

    def udp(self, port, target, data):
        return self.ip(17, target[0], lan.udp((GUEST_IP, port), target, data)[34:34 + 8 + len(data)])

    def tcp(self, port, seq, ack, flags, data=b"", window=4096):
        header = 24 if flags & lan.SYN else 20
        frame = lan.tcp((GUEST_IP, port), (lan.SERVER_IP, 80), seq, ack, flags, data, window)
        return self.ip(6, lan.SERVER_IP, frame[34:34 + header + len(data)])


class LanTests(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        self.net = lan.Lan(Path(self.root.name), b"p" * 5000)
        self.addCleanup(self.net.sock.close)
        self.guest = Guest(self.net)

    def query(self, identifier, name):
        labels = b"".join(bytes([len(part)]) + part for part in name.split(b"."))
        return struct.pack("!HHHHHH", identifier, 0x100, 1, 0, 0, 0) + labels + b"\0\0\1\0\1"

    def test_dns_lies_first_and_loses_the_first_answer(self):
        query = self.query(0x1234, b"wolfos.test")
        for want in (3, 4):
            answers = self.guest.udp(50000, (lan.DNS_IP, 53), query)
            self.assertEqual(len(answers), want)
            for lie in answers[:3]:
                self.assertEqual(lie[5][-4:], lan.FORGED_IP)
                right = (lie[1], lie[3], lie[4], lie[5][:2]) == (lan.DNS_IP, 53, 50000, query[:2])
                self.assertFalse(right, "a lie nobody could tell from the answer")
        self.assertEqual((answers[3][1], answers[3][4], answers[3][5][-4:]), (lan.DNS_IP, 50000, lan.SERVER_IP))
        missing = self.guest.udp(50001, (lan.DNS_IP, 53), self.query(7, b"nobody.test"))[3]
        self.assertEqual(missing[5][3] & 15, 3)
        self.assertEqual(self.net.problems, [])

    def test_a_connection_loses_one_of_each_and_ends_cleanly(self):
        self.assertEqual(self.guest.tcp(49152, 100, 0, lan.SYN), [])
        (reply,) = self.guest.tcp(49152, 100, 0, lan.SYN)
        self.assertEqual((reply[6], reply[7]), (101, lan.SYN | lan.ACK))
        base = reply[5] + 1
        request = b"GET / HTTP/1.0\r\nHost: wolfos.test\r\n\r\n"
        self.assertEqual(self.guest.tcp(49152, 101, base, lan.ACK, request), [])
        got = self.guest.tcp(49152, 101, base, lan.ACK, request)
        page = b"".join(item[8] for item in got)
        self.assertLessEqual(len(page), 4096, "no more than the window")
        seq, ack = 101 + len(request), base + len(page)
        while not got[-1][7] & lan.FIN:
            got = self.guest.tcp(49152, seq, ack, lan.ACK)
            page += b"".join(item[8] for item in got)
            ack = base + len(page)
        self.assertEqual(page, b"HTTP/1.0 200 OK\r\n\r\n" + b"p" * 5000)
        stream, = self.net.streams.values()
        self.assertFalse(stream.done())
        self.guest.tcp(49152, seq, ack + 1, lan.ACK | lan.FIN)
        self.assertFalse(stream.done(), "the first FIN is lost")
        self.guest.tcp(49152, seq, ack + 1, lan.ACK | lan.FIN)
        self.assertTrue(stream.done())
        self.assertEqual((self.net.lost, self.net.problems), (3, []))

    def test_dhcp_leases_the_one_address(self):
        ask = (b"\1\1\6\0" + bytes(24) + self.guest.MAC).ljust(236, b"\0") + b"\x63\x82\x53\x63"
        for kind, want in ((1, 2), (3, 5)):
            (reply,) = self.guest.udp(68, (b"\xff" * 4, 67), ask + bytes([53, 1, kind, 255]))
            message = dhcp_message(reply)
            self.assertEqual((message[3], message[4][53]), (GUEST_IP, bytes([want])))
        self.assertEqual(self.net.leased, 1)

    def test_what_should_not_be_sent_is_reported(self):
        self.guest.ip(6, lan.SERVER_IP, bytes(20))
        self.assertIn("a bad checksum", self.net.problems.pop())
        frame = lan.tcp((GUEST_IP, 50000), (lan.FORGED_IP, 80), 1, 0, lan.SYN)
        self.guest.ip(6, lan.FORGED_IP, frame[34:58])
        self.assertIn("which is nowhere", self.net.problems[0])
        self.assertIn("which is nowhere", self.net.check())


class HostTests(unittest.TestCase):
    def test_the_page_server_and_what_it_keeps(self):
        with smoke.Host(smoke.page) as web:
            with socket.create_connection(("127.0.0.1", web.port), timeout=10) as client:
                client.sendall(b"GET / HTTP/1.0\r\n\r\n")
                got = b""
                while chunk := client.recv(65536):
                    got += chunk
            smoke.wait_until(lambda: web.received[-1][1], "never ended")
        self.assertTrue(got.endswith(b"\r\n\r\n" + smoke.PAGE))
        self.assertEqual(web.received, [[b"GET / HTTP/1.0\r\n\r\n", "closed"]])


if __name__ == "__main__":
    unittest.main()
