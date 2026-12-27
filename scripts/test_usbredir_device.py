import socket
import struct
import unittest

import usbredir_device as usb


class Guest(unittest.TestCase):
    """A software device, with a socket in QEMU's place."""

    def plug_in(self, kind):
        ours, theirs = socket.socketpair()
        self.addCleanup(ours.close)
        self.addCleanup(theirs.close)

        class Listener:
            def accept(self):
                return theirs, None

        self.guest = ours
        ours.settimeout(5)
        self.device = kind(Listener())
        self.device.start()
        self.assertEqual(self.receive(12)[0], usb.HELLO)
        caps = sum(1 << c for c in (1, 3, 4, 5, 6))
        self.guest.sendall(struct.pack("<III", usb.HELLO, 68, 0) + b"test".ljust(64, b"\0") + struct.pack("<I", caps))
        self.assertEqual([self.receive()[0] for _ in range(3)], [usb.INTERFACE_INFO, usb.EP_INFO, usb.DEVICE_CONNECT])

    def exactly(self, count):
        data = b""
        while len(data) < count:
            part = self.guest.recv(count - len(data))
            self.assertTrue(part)
            data += part
        return data

    def receive(self, header=16):
        kind, length, ident = struct.unpack("<III" if header == 12 else "<IIQ", self.exactly(header))
        return kind, ident, self.exactly(length)

    def send(self, kind, body, ident=7):
        self.guest.sendall(struct.pack("<IIQ", kind, len(body), ident) + body)

    def control(self, kind, request, value, index, length, data=b""):
        self.send(usb.CONTROL, struct.pack("<BBBBHHH", kind & 0x80, request, kind, 0, value, index, length) + data)
        got, ident, body = self.receive()
        self.assertEqual((got, ident), (usb.CONTROL, 7))
        return body[3], body[10:]


class Protocol(Guest):
    """What every device does alike."""

    class Plain(usb.Device):
        NAME = b"plain"
        SPEED = usb.SPEED_FULL
        CLASS = (1, 2, 3)
        IDENTITY = (4, 5, 6)
        INTERFACES = ((0, 7, 8, 9), (1, 10, 11, 12))

        def endpoint_map(self):
            return {0x81: (3, 1, 0, 16), 0x02: (2, 0, 1, 64)}

    def test_configuration_and_unknown_messages(self):
        self.plug_in(self.Plain)
        self.send(usb.SET_CONFIGURATION, bytes([1]))
        self.assertEqual(self.receive(), (usb.CONFIGURATION_STATUS, 7, bytes([0, 1])))
        self.assertEqual(self.control(0x80, 6, 0x100, 0, 18)[0], usb.STALL)
        self.send(99, b"")
        self.device.join(5)
        self.assertIsInstance(self.device.failure, ValueError)

    def test_what_it_says_of_itself(self):
        sent = []
        plain = self.Plain(None)
        plain.send = lambda kind, body=b"", ident=0: sent.append((kind, body))
        plain.plug()
        interfaces, endpoints, connect = (body for _, body in sent)
        self.assertEqual(len(interfaces), 4 + 4 * 32)
        self.assertEqual([interfaces[at:at + 2] for at in range(4, 132, 32)], [b"\0\1", b"\7\n", b"\x08\x0b", b"\x09\x0c"])
        self.assertEqual((endpoints[17], endpoints[2], endpoints[1], endpoints[64 + 2]), (3, 2, 255, 1))
        self.assertEqual(struct.unpack_from("<H", endpoints, 96 + 34)[0], 16)
        self.assertEqual(connect, struct.pack("<BBBBHHH", 1, 1, 2, 3, 4, 5, 6))


if __name__ == "__main__":
    unittest.main()
