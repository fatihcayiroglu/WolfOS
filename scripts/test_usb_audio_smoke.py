import struct
import unittest

import usb_audio_smoke as smoke
import usbredir_audio_device as device
import usbredir_device as usb
from test_usbredir_device import Guest


def heard(second_at=10_000, second=None):
    out = [(0, 0)] * 100
    second = second or [tuple(map(smoke.half, smoke.tone(1, i))) for i in range(smoke.SECOND)]
    for i in range(smoke.FIRST):
        a, b = smoke.tone(0, i)
        x, y = second[i - second_at] if 0 <= i - second_at < len(second) else (0, 0)
        out.append((a + x, b + y))
    return out + [(0, 0)] * 50


def output(version):
    recorded, feedback = (12000, 1800) if version == 2 else (0, 0)
    found = [f"WOLFOS_USB_AUDIO_DEVICE port=5 slot=1 {smoke.DEVICE[version]}"]
    found += [f"WOLFOS_USB_AUDIO_FORMAT {f}" for f in smoke.FORMATS[version]]
    return found + ["WOLFOS_USB_AUDIO stage=detach port=5", "WOLFOS_USB_AUDIO stage=attach port=5"] + found + [
        f"WOLFOS_USB_AUDIO_OK programs=2 first=36000 second=12000 recorded={recorded} unplugged=1 replugged=1 again=9600 "
        f"feedback={feedback} restarts=0/0 dropped=0 failed=0 purged=1", "WOLFOS_XHCI_OK x", "WOLFOS_BOOT_OK"]


class Output(unittest.TestCase):
    def test_accepts_both_devices(self):
        for version in (1, 2):
            self.assertIsNone(smoke.check_output("\r\n".join(output(version)), version))
            self.assertIsNotNone(smoke.check_output("\r\n".join(output(version)), 3 - version))

    def test_every_line_is_needed_once(self):
        rows = output(2)
        for i in range(len(rows)):
            self.assertIsNotNone(smoke.check_output("\n".join(rows[:i] + rows[i + 1:]), 2), rows[i])

    def test_wrong_evidence_is_refused(self):
        good = "\n".join(output(2))
        for old, new in (("failed=0", "failed=1"), ("dropped=0", "dropped=2"), ("recorded=12000", "recorded=0"),
                         ("feedback=1800", "feedback=3"), ("refused=1", "refused=0"),
                         ("WOLFOS_BOOT_OK", "WOLFOS_AUDIO_DEVICE_FAILED reason=x\nWOLFOS_BOOT_OK")):
            self.assertIsNotNone(smoke.check_output(good.replace(old, new), 2), new)


class Sound(unittest.TestCase):
    def test_the_pair_is_an_exact_sum(self):
        listener = smoke.Listener(heard())
        self.assertEqual(listener.pair(), 10_000)
        listener.end()
        frames = heard()
        frames[15_000] = (frames[15_000][0] + 1, frames[15_000][1])
        with self.assertRaises(ValueError):
            smoke.Listener(frames).pair()
        del frames[15_000]  # a lost frame
        with self.assertRaises(ValueError):
            smoke.Listener(frames).pair()
        with self.assertRaises(ValueError):
            smoke.Listener(heard(second=[(0, 0)])).pair()

    def test_the_recording_is_the_microphone_unbroken(self):
        frames = [(device.mic(777 + i),) * 2 for i in range(smoke.ECHO)]
        self.assertEqual(smoke.Listener([(0, 0)] + frames).echo(), 777)
        with self.assertRaises(ValueError):
            smoke.Listener(frames[:500] + frames[501:] + [(1, 1)]).echo()

    def test_the_unplugged_sound_ends_anywhere_but_at_once(self):
        frames = [smoke.tone(0, i) for i in range(smoke.MIDDLE + 7)]
        listener = smoke.Listener(frames)
        self.assertEqual(listener.cut_short(), smoke.MIDDLE + 7)
        listener.end()
        with self.assertRaises(ValueError):
            smoke.Listener(frames[:100]).cut_short()
        with self.assertRaises(ValueError):
            smoke.Listener([(1, 2)]).end()

    def test_padding_bits_must_be_zero(self):
        self.assertEqual(smoke.frames32(struct.pack("<ii", 5 << 16, -3 << 16)), [(5, -3)])
        with self.assertRaises(ValueError):
            smoke.frames32(struct.pack("<ii", 5 << 16 | 1, 0))

    def test_the_pace_is_the_devices(self):
        asked = [7 if i % 32 == 0 else 6 for i in range(6000)]
        smoke.check_pace(asked)
        for wrong in ([6] * 6000, asked[:4000], [8] + asked):
            with self.assertRaises(ValueError):
                smoke.check_pace(wrong)


class Headset(Guest):
    """The software device, with a socket in QEMU's place."""

    def setUp(self):
        self.plug_in(device.Headset)

    def test_descriptors_and_requests(self):
        status, config = self.control(0x80, 6, 0x200, 0, 1024)
        self.assertEqual((status, struct.unpack_from("<H", config, 2)[0]), (0, len(config)))
        at = 0
        while at < len(config):
            self.assertGreaterEqual(config[at], 2)
            at += config[at]
        self.assertEqual(at, len(config))
        self.assertEqual(self.control(0x21, 1, 0x100, 0x900, 4, struct.pack("<I", 48000)), (0, b""))
        self.assertEqual(self.control(0xA1, 1, 0x100, 0x900, 4), (0, struct.pack("<I", 48000)))
        self.assertEqual(self.control(0xA1, 2, 0x201, 0x500, 8)[0], usb.STALL)

    def test_playing_paces_the_microphone(self):
        self.device.rate = 48000
        for interface in (1, 2):
            self.send(device.SET_ALT, bytes([interface, 1]))
            self.assertEqual([self.receive()[0] for _ in range(2)], [usb.EP_INFO, device.ALT_STATUS])
        self.send(device.START_ISO, bytes([device.IN, 1, 1]))
        self.assertEqual(self.receive()[0], device.ISO_STATUS)
        for _ in range(520):
            kind, _, body = self.receive()
            self.assertEqual((kind, len(body)), (device.ISO, 4 + 18))
        self.send(device.ISO, struct.pack("<BBH", device.OUT, 0, 48) + bytes(48))
        _, _, body = self.receive()
        self.assertEqual(struct.unpack("<h", body[5:7])[0], device.mic(520 * 6))
        self.assertEqual((len(self.device.played[0]), self.device.packets[0]), (48, [6]))

    def test_a_packet_at_the_wrong_rate_ends_the_run(self):
        self.send(device.ISO, struct.pack("<BBH", device.OUT, 0, 48) + bytes(48))
        self.device.join(5)
        self.assertIsInstance(self.device.failure, ValueError)

    def test_the_next_plug_waits_for_the_last_goodbye(self):
        self.device.unplug()
        self.assertEqual(self.receive()[0], usb.DEVICE_DISCONNECT)
        self.send(device.ISO, struct.pack("<BBH", device.OUT, 0, 48) + bytes(48))  # sent before QEMU knew
        self.assertFalse(self.device.gone.is_set())
        self.send(usb.DISCONNECT_ACK, b"")
        self.device.plug()
        self.assertEqual([self.receive()[0] for _ in range(3)], [usb.INTERFACE_INFO, usb.EP_INFO, usb.DEVICE_CONNECT])
        self.assertIsNone(self.device.failure)
        self.assertEqual(len(self.device.played), 2)


if __name__ == "__main__":
    unittest.main()
