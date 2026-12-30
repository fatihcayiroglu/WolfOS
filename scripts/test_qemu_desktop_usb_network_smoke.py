import socket
import struct
import unittest

import usbredir_device as usb
from qemu_desktop_usb_network_smoke import check
from test_usbredir_device import Guest
from usbredir_network_device import ADDRESS, BULK, DATA_IN, DATA_OUT, Adapter, Phone

GOOD = """WOLFOS_DEVICE_LEFT_OUT name=ahci reason=no_sata_disk
WOLFOS_USB_NETWORK protocol=ncm configuration=2 address=52:54:00:c0:ff:ee
WOLFOS_NET_DESKTOP_OK received=1 sent=1
WOLFOS_USB_OK plugged=1 unplugged=0
"""


class Check(unittest.TestCase):
    def test_what_the_kernel_says(self):
        self.assertIsNone(check(GOOD, 1, ["ncm"]))
        for bad in (GOOD + "WOLFOS_USB_TROUBLE port=1 reason=x\n", GOOD + "WOLFOS_DEVICE_LEFT_OUT name=e1000e reason=x\n",
                    GOOD.replace("plugged=1", "plugged=2"), GOOD.replace("WOLFOS_NET_DESKTOP_OK", "-"), GOOD.replace("=ncm", "=ecm")):
            self.assertIsNotNone(check(bad, 1, ["ncm"]))


class Networks(Guest):
    def plug_in(self, kind):
        self.far, wire = (socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2))
        for one in (self.far, wire):
            one.bind(("127.0.0.1", 0))
            one.settimeout(5)
            self.addCleanup(one.close)
        self.near = wire.getsockname()
        super().plug_in(lambda listener: kind(listener, wire, self.far.getsockname()))

    def bulk(self, endpoint, data=b"", length=0, ident=9):
        length = len(data) or length
        self.send(BULK, struct.pack("<BBHIH", endpoint, 0, length, 0, 0) + data, ident)

    def test_an_adapter(self):
        self.plug_in(Adapter)
        self.assertEqual(self.control(0x80, 6, 0x201, 0, 255)[1][5], 2)
        # A block before the format was agreed on is the guest's mistake.
        self.assertEqual(self.control(0x21, 0x84, 0, 0, 0)[0], usb.SUCCESS)
        with self.device.lock:
            self.device.setting, self.device.chosen = 1, 2
        frame = bytes(60)
        block = b"NCMH" + struct.pack("<HHHH", 12, 1, 90, 12) + b"NCM0" + struct.pack("<HHHHHH", 16, 0, 30, 60, 0, 0) + bytes(2) + frame
        self.bulk(DATA_OUT, block)
        self.assertEqual(self.receive()[0], BULK)
        self.assertEqual(self.far.recv(2048), frame)
        with self.assertRaises(ValueError):
            list(self.device.unpack(block[:-1]))
        self.bulk(DATA_IN, length=4096)
        self.far.sendto(b"\x01" * 70, self.near)
        self.assertIn(b"\x01" * 70, self.receive()[2])

    def test_a_telephone(self):
        self.plug_in(Phone)
        self.assertEqual(self.control(0xA1, 1, 0, 0, 1025)[1], b"\0")
        begin = struct.pack("<6I", 2, 24, 1, 1, 0, 4096)
        self.assertEqual(self.control(0x21, 0, 0, 0, 24, begin)[0], usb.SUCCESS)
        # Someone else's answer first.
        first, second = (self.control(0xA1, 1, 0, 0, 1025)[1] for _ in range(2))
        self.assertEqual([struct.unpack_from("<I", first, 8)[0], struct.unpack_from("<II", second, 8)], [99, (1, 0)])
        self.control(0x21, 0, 0, 0, 28, struct.pack("<7I", 4, 28, 2, 0x01010101, 0, 0, 0))
        self.assertEqual(self.control(0xA1, 1, 0, 0, 1025)[1][24:], ADDRESS)


# Its own tests are run with it, not here.
del Guest

if __name__ == "__main__":
    unittest.main()
