import unittest
from types import SimpleNamespace

from protected_desktop_smoke import DEVICES
from qemu_desktop_usb_smoke import check, place, runs


def log(plugged=("disk", "keyboard"), unplugged=1, refused=0, extra=()):
    frames, reads, writes, both = DEVICES["xhci"]
    return "\r\n".join([
        f"WOLFOS_DEVICE_ATTACHED name=xhci bdf=00:02.0 sid=0x0010 domain=1 iova_base=0x4000000000 mapped={frames} "
        f"read_only={reads} write_only={writes} read_write={both} isolation=111111 permits=1",
        *(f"WOLFOS_USB_PLUGGED port={n}.2 slot={n} speed=high id=0627:0001 kind={kind}" for n, kind in enumerate(plugged, 1)),
        *extra,
        f"WOLFOS_USB_OK plugged={len(plugged)} unplugged={unplugged} refused={refused} reports=9 lost=0 restarts=0 stopped=0",
        f"WOLFOS_DEVICE_CLOSED name=xhci domain=1 mappings_revoked={frames} detached=1 bus_master_left=0", ""])


class Usb(unittest.TestCase):
    def check(self, output):
        return check(output, ("xhci",), ["keyboard", "disk"], 1, 0)

    def test_exactly_these_devices_came_and_went(self):
        self.assertIsNone(self.check(log()))
        self.assertIsNone(self.check(log(extra=["WOLFOS_DEVICE_LEFT_OUT name=ahci reason=no_sata_disk"])))
        for wrong in (log(("disk",)), log(unplugged=0), log(refused=1), log(("disk", "mouse")),
                      log().replace("lost=0", "lost=1"), log().replace("DEVICE_CLOSED", "DEVICE_GONE")):
            self.assertIsNotNone(self.check(wrong))

    def test_trouble_is_not_success(self):
        for line in ("WOLFOS_USB_TROUBLE port=1 reason=report_failed", "WOLFOS_USB_STOPPED reason=halt_timeout",
                     "WOLFOS_DEVICE_LEFT_OUT name=xhci reason=reset_timeout", "WOLFOS_DISK_FAILED reason=unplugged"):
            self.assertIn("forbidden", self.check(log(extra=[line])))

    def test_the_tablet_hits_the_pixel_it_aims_at(self):
        screen = SimpleNamespace(width=1280, height=800)
        for x in range(1280):
            across, down = place(screen, (x, x % 800))
            # As usb_input::place and the desktop take it, for QEMU's 0..32767.
            self.assertEqual((across["data"]["value"] * 1280 >> 15, down["data"]["value"] * 800 >> 15), (x, x % 800))

    def test_a_held_keys_letters_are_counted(self):
        self.assertEqual(runs(b"xx aaaa\n aa a\n", b"a"), [4, 1])


if __name__ == "__main__":
    unittest.main()
