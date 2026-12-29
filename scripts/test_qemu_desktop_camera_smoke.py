import struct
import unittest

from qemu_desktop_camera_smoke import bottom_row, settled, shown
from usbredir_camera_device import HEADER, SETTINGS, SIZES, Webcam, configuration, payload, picture, rgb


class Camera(unittest.TestCase):
    def test_the_configuration_is_as_long_as_it_says(self):
        data = configuration()
        self.assertEqual(struct.unpack_from("<H", data, 2)[0], len(data))
        at, interfaces, video = 0, set(), None
        while at < len(data):
            if data[at + 1] == 4:
                interfaces.add(data[at + 2])
            if data[at + 1:at + 3] == b"\x24\x01" and data[at] == 15:
                video = at
            at += data[at]
        self.assertEqual((at, interfaces), (len(data), {0, 1, 2, 3}))
        # The pictures' descriptors end where the next setting begins.
        length = struct.unpack_from("<H", data, video + 4)[0]
        self.assertEqual(data[video + length:][:4], bytes([9, 4, 1, 1]))

    def test_only_the_paces_that_fit_a_setting(self):
        room = max(size for size in SETTINGS.values() if size <= 1024)
        self.assertLessEqual(payload(2, 330_000), room)
        self.assertGreater(payload(1, 330_000), room)
        self.assertLessEqual(payload(1, 1_000_000), room)

    def test_every_fourth_picture_is_broken(self):
        camera = Webcam.__new__(Webcam)
        camera.probe = struct.pack("<HBBI", 1, 2, 3, 330_000) + bytes(26)
        camera.kept, camera.turn, camera.number = {}, 0, 0
        whole, turn, data, bad = [], 0, b"", False
        packets = camera.cut()
        while camera.number < 12:
            packet = next(packets)
            self.assertLessEqual(len(packet), payload(3, 330_000))
            if packet[1] & 1 != turn:
                turn, data, bad = packet[1] & 1, b"", False
            data += packet[HEADER:]
            bad |= packet[1] & 0x40 != 0
            if packet[1] & 2:
                whole.append(not bad and data == picture(*SIZES[3], camera.number % 16))
        self.assertEqual(whole, [number % 4 != 3 for number in range(12)])

    def test_a_picture_on_the_screen(self):
        image = rgb(picture(16, 2, 1))
        width = 20
        screen = bytearray(width * 4 * 3)
        for y in range(2):
            at = ((y + 1) * width + 3) * 3
            screen[at:at + 48] = image[y * 48:][:48]
        head = b"P6\n20 4\n255\n"
        self.assertEqual(shown(head + screen, (16, 2), {1: image}), 1)
        self.assertIsNone(shown(head + bytes(len(screen)), (16, 2), {1: image}))
        screen[(2 * width + 3) * 3] ^= 1
        with self.assertRaises(ValueError):
            shown(head + screen, (16, 2), {1: image})
        # Caught while it is painted, the next capture shows it whole; one that
        # stays torn is an error, and so is one that is torn every time.
        torn, fine = head + bytes(screen), bytearray(screen)
        fine[(2 * width + 3) * 3] ^= 1
        captures = [torn, head + fine]
        self.assertEqual(settled(lambda: captures.pop(0), (16, 2), {1: image}), 1)
        with self.assertRaises(ValueError):
            settled(lambda: torn, (16, 2), {1: image})
        self.assertEqual(bottom_row(bytes([1, 2, 3, 4, 5, 6]), 1), bytes([6, 5, 4]))


if __name__ == "__main__":
    unittest.main()
