"""Strict evidence tests for the USB desktop terminal smoke."""
import unittest
from qemu_desktop_terminal_live_smoke import SOURCE, fnv, published
from qemu_usb_desktop_terminal_smoke import qemu_command, validate

VALUES = published(SOURCE.read_text())
KEYS = VALUES["LIVE_KEYS"]


def ok_line(irqs=27, eois=27, keyboard="usb-xhci-msix", **override):
    read = VALUES["LIVE_READ"]
    fields = {
        "reads": len(KEYS), "read": len(read), "read_fnv": f"{fnv(read):#018x}",
        "irqs": irqs, "eois": eois, "dropped": 0,
        "repaints": VALUES["LIVE_REPAINTS"], "written": VALUES["LIVE_WRITTEN"],
        "image_fnv": f"{VALUES['LIVE_FNV']:#018x}", "full_fnv": f"{VALUES['LIVE_FNV']:#018x}",
        "scanout_fnv": f"{VALUES['LIVE_FNV']:#018x}",
        "match": 1, "restored": 1, "native_accel": 0,
    }
    fields.update(override)
    return (f"WOLFOS_DESKTOP_LIVE_OK keyboard={keyboard} layout=tr-q "
            + " ".join(f"{k}={v}" for k, v in fields.items()))


def kept_line(**override):
    fields = {"usage": "0x04", "reports": 30, "after_line": 3, "messages": 30, "exact": 30,
              "rollovers": 0, "ring_wraps": 4, "published": 1, "withdrawn": 0,
              "outstanding": 1}
    fields.update(override)
    return "WOLFOS_DESKTOP_USB_KEPT " + " ".join(f"{k}={v}" for k, v in fields.items())


def good(line_reports=27, ready="port=5 slot=1 dci=3", ok=None, kept=None, extra=()):
    rows = ["WOLFOS_XHCI_RESET_OK", "WOLFOS_XHCI_HID_WAIT port=5 slot=1 dci=3",
            f"WOLFOS_DESKTOP_USB_READY {ready} vector=0x44 layout=tr-q focus=terminal"]
    rows += [f"WOLFOS_DESKTOP_TYPED reads={n}" for n in range(1, len(KEYS) + 1)]
    rows.append(ok or ok_line(irqs=line_reports, eois=line_reports))
    rows.append(f"WOLFOS_DESKTOP_USB_KEEP_WAIT reports={line_reports} messages={line_reports}")
    rows.append(kept or kept_line(after_line=30 - line_reports))
    rows += list(extra)
    return "\r\n".join(rows) + "\r\n"


class UsbDesktopTerminalEvidenceTests(unittest.TestCase):
    def test_realistic_success(self):
        self.assertIsNone(validate(good(), VALUES))
        # Enter's release may already be in when the line is done.
        self.assertIsNone(validate(good(line_reports=28), VALUES))

    def test_the_screen_must_be_the_published_one(self):
        bad = ok_line(image_fnv="0x0000000000000001")
        self.assertIsNotNone(validate(good(ok=bad), VALUES))
        # The PS/2 run's line is not the USB run's.
        self.assertIsNotNone(validate(good(ok=ok_line(keyboard="ps2-irq1")), VALUES))

    def test_counts_must_hold(self):
        self.assertIsNotNone(validate(good(ok=ok_line(irqs=27, eois=26)), VALUES))
        self.assertIsNotNone(validate(good(line_reports=26), VALUES))
        self.assertIsNotNone(validate(good(kept=kept_line(reports=31, after_line=4,
                                                            messages=31, exact=31)), VALUES))
        self.assertIsNotNone(validate(good(kept=kept_line(after_line=2)), VALUES))
        self.assertIsNotNone(validate(good(kept=kept_line(exact=29)), VALUES))
        self.assertIsNotNone(validate(good(kept=kept_line(ring_wraps=3)), VALUES))
        self.assertIsNotNone(validate(good(kept=kept_line(withdrawn=1)), VALUES))
        self.assertIsNotNone(validate(good(kept=kept_line(usage="0x05")), VALUES))

    def test_the_desktop_serves_the_keyboard_it_found(self):
        self.assertIsNotNone(validate(good(ready="port=7 slot=2 dci=3"), VALUES))

    def test_the_line_path_and_returning_are_forbidden(self):
        for row in ("WOLFOS_XHCI_TYPE_WAIT port=5 slot=1 dci=3 vector=0x44", "WOLFOS_BOOT_OK",
                    "WOLFOS_DESKTOP_USB_FAIL reason=x", "WOLFOS_XHCI_ERROR reason=x"):
            self.assertIsNotNone(validate(good(extra=[row]), VALUES), row)

    def test_reads_and_order(self):
        text = good().replace("WOLFOS_DESKTOP_TYPED reads=5\r\n", "")
        self.assertIsNotNone(validate(text, VALUES))
        rows = good().split("\r\n")
        rows[-2], rows[-3] = rows[-3], rows[-2]
        self.assertIsNotNone(validate("\r\n".join(rows), VALUES))

    def test_qemu_gets_the_usb_keyboard_and_debug_exit(self):
        from pathlib import Path
        cmd = " ".join(qemu_command(Path("x.iso"), Path("m.sock")))
        self.assertIn("usb-kbd,bus=xhci.0,port=1", cmd)
        self.assertIn("isa-debug-exit,iobase=0xf4", cmd)
        self.assertIn("-serial stdio", cmd)


if __name__ == "__main__":
    unittest.main()
