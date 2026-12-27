import re
import struct
import unittest

import bluetooth_smoke as smoke
import usbredir_bluetooth_device as air
import usbredir_device as usb
from test_usbredir_device import Guest

STAGES = iter(["WOLFOS_BLUETOOTH stage=detach port=5", "WOLFOS_BLUETOOTH stage=attach port=5"])
ROWS = [next(STAGES) if isinstance(row, re.Pattern) else row for row in smoke.SAID]
FRAMES = "mapped=34 read_only=21 write_only=5 read_write=8"


class Output(unittest.TestCase):
    def test_the_whole_run_passes(self):
        self.assertIsNone(smoke.check_output("\r\n".join(["boot", *ROWS, "WOLFOS_BLUETOOTH_IOMMU_OK x"])))

    def test_every_line_once_and_in_order(self):
        for i, row in enumerate(ROWS):
            self.assertIsNotNone(smoke.check_output("\n".join(ROWS[:i] + ROWS[i + 1:])), row)
            self.assertIsNotNone(smoke.check_output("\n".join(ROWS[:i] + [row] + ROWS[i:])), row)

    def test_a_terminal_escape_or_a_wrong_value_is_refused(self):
        good = "\n".join(ROWS)
        for old, new in (("?[2J", "\x1b[2J"), ("battery=87", "battery=88"), ("used=0", "used=1"), ("purged=1", "purged=0"),
                         ("needs_pairing=1", "needs_pairing=0"), ("overlooked=3", "overlooked=0")):
            self.assertIn(old, good)
            self.assertIsNotNone(smoke.check_output(good.replace(old, new)), new)

    def test_the_least_access_is_exact(self):
        line = f"WOLFOS_BLUETOOTH_IOMMU_DRIVER_OK controller_was_enabled=0 {FRAMES} faults_during_io=0"
        self.assertIsNone(smoke.check_driver(smoke.DRIVER.search(line)))
        self.assertIsNotNone(smoke.check_driver(smoke.DRIVER.search(line.replace("read_only=21", "read_only=20"))))


class Told:
    """A controller that was told exactly what it should be."""

    def __init__(self):
        own = iter([bytes([1, 2, 3, 4, 5, 6]), bytes([1, 2, 3, 4, 5, 7])])
        self.commands = [[(op, next(own) if value is None else value) for op, value in want] for want in smoke.COMMANDS]
        self.asked = [list(asked) for asked in smoke.ASKED]


class Commands(unittest.TestCase):
    def test_what_the_controller_was_told(self):
        self.assertIsNone(smoke.check_controller(Told()))

        def wrong(change):
            told = Told()
            change(told)
            self.assertIsNotNone(smoke.check_controller(told))

        wrong(lambda t: t.commands.pop())
        wrong(lambda t: t.commands[0].pop())
        wrong(lambda t: t.commands[0].append((air.RESET, b"")))
        wrong(lambda t: t.commands[1].reverse())
        wrong(lambda t: t.asked[0].pop())

    def test_the_address_on_air_is_private_and_new(self):
        for own in (air.ADDRESS, bytes([1, 2, 3, 4, 5, 0x46]), bytes([1, 2, 3, 4, 5, 6])):
            told = Told()
            told.commands[1][8] = (air.LE_ADDRESS, own)
            self.assertIsNotNone(smoke.check_controller(told), own)


class Controller(Guest):
    """The software controller, with a socket in QEMU's place."""

    def setUp(self):
        self.plug_in(air.Controller)

    def listen(self):
        self.send(air.START_INTERRUPT, bytes([air.EVENTS]))
        self.assertEqual(self.receive()[0], air.INTERRUPT_STATUS)

    def event(self):
        whole = b""
        while len(whole) < 2 or len(whole) < 2 + whole[1]:
            kind, _, body = self.receive()
            self.assertEqual((kind, body[0]), (air.INTERRUPT, air.EVENTS))
            self.assertLessEqual(len(body) - 4, air.EVENT_PACKET)
            whole += body[4:]
        return whole

    def order(self, opcode, body=b""):
        packet = struct.pack("<HB", opcode, len(body)) + body
        self.assertEqual(self.control(0x20, 0, 0, 0, len(packet), packet), (0, b""))

    def ready(self):
        self.listen()
        self.order(air.RESET)
        self.assertEqual(self.event(), bytes([0x0E, 4, 1, 3, 0x0C, 0]))

    def fails(self):
        self.device.join(5)
        self.assertIsInstance(self.device.failure, ValueError)

    def test_events_wait_until_they_are_polled_for(self):
        self.order(air.RESET)
        self.listen()
        self.assertEqual(self.event()[0], 0x0E)

    def test_a_scan_reports_everyone(self):
        self.ready()
        self.order(air.SCAN, b"\1\1")
        self.event()
        events = [self.event() for _ in air.AIR]
        self.assertEqual(sum(e[3] for e in events), air.DEVICES + 1)
        self.assertTrue(all(e[0] == 0x3E and e[2] == 2 for e in events))

    def test_a_link_to_the_sensor(self):
        self.ready()
        self.order(*smoke.connect(air.SENSOR))
        self.assertEqual(self.event(), struct.pack("<BBBBH", 0x0F, 4, 0, 1, air.CONNECT))
        self.assertEqual(self.event()[2:5], bytes([1, 0, air.HANDLE]))
        greeting = air.Peer().greet()
        for channel, message, _ in greeting:
            self.send(air.BULK, struct.pack("<BBHIH", air.DATA_IN, 0, 64, 0, 0), ident=9)
            kind, ident, body = self.receive()
            self.assertEqual((kind, ident, body[10:]), (air.BULK, 9, struct.pack("<HHHH", 0x2040, len(message) + 4, len(message), channel) + message))
        # Leaving without the answers it waits for is a failure.
        self.send(usb.CONTROL, struct.pack("<BBBBHHH", 0, 0, 0x20, 0, 0, 0, 6) + struct.pack("<HBHB", air.DISCONNECT, 3, air.HANDLE, 0x13))
        self.fails()

    def test_what_breaks_hci_is_refused(self):
        self.ready()
        packet = struct.pack("<HB", 0x2006, 0)
        self.send(usb.CONTROL, struct.pack("<BBBBHHH", 0, 0, 0x20, 0, 0, 0, 3) + packet)
        self.fails()

    def test_the_first_command_must_be_a_reset(self):
        self.send(usb.CONTROL, struct.pack("<BBBBHHH", 0, 0, 0x20, 0, 0, 0, 3) + struct.pack("<HB", air.VERSION, 0))
        self.fails()

    def test_data_without_a_link_is_refused(self):
        self.ready()
        packet = struct.pack("<HHHH", air.HANDLE, 7, 3, 4) + smoke.MTU
        self.send(air.BULK, struct.pack("<BBHIH", air.DATA_OUT, 0, len(packet), 0, 0) + packet)
        self.fails()


class Peers(unittest.TestCase):
    def test_what_they_answer(self):
        self.assertEqual(air.Peer().ask(smoke.read(0x2A19)), bytes([9, 3, 8, 0, air.BATTERY]))
        self.assertEqual(air.Peer().ask(smoke.services(10)[0]), bytes([1, 0x10, 10, 0, 0x0A]))
        self.assertEqual(air.Keyboard().ask(smoke.read(0x2A4A))[4], 0x0F)
        with self.assertRaises(ValueError):
            air.Peer().ask(b"\x12\x08\x00\x01")  # a write nobody should send


if __name__ == "__main__":
    unittest.main()
