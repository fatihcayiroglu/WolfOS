"""Strict evidence tests for the USB tablet desktop smoke."""
import unittest

from qemu_desktop_terminal_live_smoke import SOURCE, fnv
from qemu_usb_desktop_pointer_smoke import (DEVICES, expected_reports, pointer_values,
                                            qemu_command, scale, validate)

VALUES = pointer_values(SOURCE.read_text())
KEYS = VALUES["LIVE_KEYS"]


def live_ok(irqs=38, eois=38, **override):
    read = VALUES["POINTER_READ"]
    fnv_hex = f"{VALUES['POINTER_FNV']:#018x}"
    fields = {
        "reads": len(KEYS) + 1, "read": len(read), "read_fnv": f"{fnv(read):#018x}",
        "irqs": irqs, "eois": eois, "dropped": 0,
        "repaints": VALUES["POINTER_REPAINTS"], "written": VALUES["POINTER_WRITTEN"],
        "image_fnv": fnv_hex, "full_fnv": fnv_hex, "scanout_fnv": fnv_hex,
        "match": 1, "restored": 1, "native_accel": 0,
    }
    fields.update(override)
    return ("WOLFOS_DESKTOP_LIVE_OK keyboard=usb-xhci-msix layout=tr-q "
            + " ".join(f"{k}={v}" for k, v in fields.items()))


def pointer_ok(line_reports=27, **override):
    fields = {"clicks": 2, "pointer_reports": 6, "key_reports": 32,
              "after_line": 32 - line_reports, "messages": 38, "exact": 38,
              "pointer_ring_wraps": 1, "focus": "terminal", "panel_key_read": 0,
              "published": 1, "withdrawn": 0, "outstanding": 2}
    fields.update(override)
    return "WOLFOS_DESKTOP_POINTER_OK " + " ".join(f"{k}={v}" for k, v in fields.items())


def report_rows(reports=None):
    rows = reports if reports is not None else expected_reports(VALUES)
    return [f"WOLFOS_DESKTOP_POINTER report={n} buttons={b} x={x} y={y} at={sx},{sy} focus={f}"
            for n, (b, x, y, sx, sy, f) in enumerate(rows, 1)]


def good(line_reports=27, reports=None, ok=None, live=None, extra=(),
         pready="port=5 slot=1 dci=3 absolute=1 x_max=0x7fff y_max=0x7fff buttons=5",
         ready="port=7 slot=2 dci=3", key_reads=None):
    count = len(KEYS)
    rep = report_rows(reports)
    rows = ["WOLFOS_XHCI_RESET_OK", "WOLFOS_XHCI_HID_WAIT port=7 slot=2 dci=3",
            f"WOLFOS_DESKTOP_USB_READY {ready} vector=0x44 layout=tr-q focus=terminal",
            f"WOLFOS_DESKTOP_POINTER_READY {pready} outstanding=1"]
    rows += [f"WOLFOS_DESKTOP_TYPED reads={n}" for n in range(1, count + 1)]
    rows.append(f"WOLFOS_DESKTOP_POINTER_WAIT reports={line_reports} messages={line_reports} "
                "focus=terminal")
    rows += rep[:3]
    rows.append("WOLFOS_DESKTOP_POINTER_CLICK n=1 focus=panel")
    rows.append(f"WOLFOS_DESKTOP_POINTER_KEY usage=0x04 focus=panel read=0 "
                f"reads={count if key_reads is None else key_reads}")
    rows += rep[3:]
    rows.append("WOLFOS_DESKTOP_POINTER_CLICK n=2 focus=terminal")
    rows.append(f"WOLFOS_DESKTOP_TYPED reads={count + 1}")
    rows.append(live or live_ok())
    rows.append(ok or pointer_ok(line_reports))
    rows += list(extra)
    return "\r\n".join(rows) + "\r\n"


class UsbDesktopPointerEvidenceTests(unittest.TestCase):
    def test_realistic_success(self):
        self.assertIsNone(validate(good(), VALUES))
        # Enter's release may already be in when the line is done.
        self.assertIsNone(validate(good(line_reports=28), VALUES))

    def test_the_published_points_and_the_kernels_scaling(self):
        # The same points the Rust host test lands on the panel and the
        # terminal.
        self.assertEqual(expected_reports(VALUES)[0][3:5], (40, 40))
        self.assertEqual(expected_reports(VALUES)[3][3:5], (230, 130))
        self.assertEqual(scale(0x7fff, 0x7fff, 320), 319)
        with self.assertRaises(ValueError):
            scale(0x8000, 0x7fff, 320)
        focus = [row[5] for row in expected_reports(VALUES)]
        self.assertEqual(focus, ["terminal", "panel", "panel", "panel", "terminal", "terminal"])

    def test_the_tablet_comes_first_and_the_keyboard_second(self):
        self.assertEqual([d for d, _ in DEVICES], ["usb-tablet", "usb-kbd"])
        cmd = " ".join(qemu_command(__import__("pathlib").Path("x.iso"),
                                    __import__("pathlib").Path("m"),
                                    __import__("pathlib").Path("q")))
        self.assertIn("-qmp unix:q,server,nowait", cmd)
        self.assertLess(cmd.index("usb-tablet,bus=xhci.0,port=1"),
                        cmd.index("usb-kbd,bus=xhci.0,port=3"))

    def test_the_screen_must_be_the_published_one(self):
        self.assertIsNotNone(validate(good(live=live_ok(image_fnv="0x0000000000000001")),
                                      VALUES))
        # The keyboard-only screen is not this one.
        self.assertIsNotNone(validate(good(live=live_ok(
            image_fnv=f"{VALUES['LIVE_FNV']:#018x}", full_fnv=f"{VALUES['LIVE_FNV']:#018x}",
            scanout_fnv=f"{VALUES['LIVE_FNV']:#018x}")), VALUES))
        self.assertIsNotNone(validate(good(live=live_ok(reads=len(KEYS))), VALUES))

    def test_every_tablet_report_must_be_the_expected_one(self):
        rows = expected_reports(VALUES)
        missed = list(rows)
        missed[1] = (1, *rows[1][1:5], "terminal")
        self.assertIsNotNone(validate(good(reports=missed), VALUES))
        moved = list(rows)
        moved[0] = (0, rows[0][1] + 1, *rows[0][2:])
        self.assertIsNotNone(validate(good(reports=moved), VALUES))
        scaled = list(rows)
        scaled[4] = (*rows[4][:3], 231, rows[4][4], rows[4][5])
        self.assertIsNotNone(validate(good(reports=scaled), VALUES))
        text = good().replace("WOLFOS_DESKTOP_POINTER report=6 ", "WOLFOS_DESKTOP_POINTER report=7 ")
        self.assertIsNotNone(validate(text, VALUES))
        extra = rows + [rows[-1]]
        self.assertIsNotNone(validate(good(reports=extra), VALUES))

    def test_the_panel_key_must_not_be_read(self):
        self.assertIsNotNone(validate(good(key_reads=len(KEYS) + 1), VALUES))
        text = good().replace("focus=panel read=0", "focus=panel read=1")
        self.assertIsNotNone(validate(text, VALUES))

    def test_counts_must_hold(self):
        self.assertIsNotNone(validate(good(live=live_ok(irqs=38, eois=37)), VALUES))
        self.assertIsNotNone(validate(good(line_reports=26), VALUES))
        for override in ({"pointer_reports": 7}, {"key_reports": 33, "after_line": 6},
                         {"after_line": 4}, {"exact": 37}, {"messages": 37},
                         {"pointer_ring_wraps": 0}, {"withdrawn": 1}, {"clicks": 1},
                         {"panel_key_read": 1}, {"outstanding": 1}):
            self.assertIsNotNone(validate(good(ok=pointer_ok(**override)), VALUES), override)

    def test_the_devices_must_be_the_tablet_and_the_keyboard(self):
        self.assertIsNotNone(validate(good(ready="port=5 slot=1 dci=3"), VALUES))
        same_slot = "port=5 slot=2 dci=3 absolute=1 x_max=0x7fff y_max=0x7fff buttons=5"
        self.assertIsNotNone(validate(good(pready=same_slot), VALUES))
        small = "port=5 slot=1 dci=3 absolute=1 x_max=0x3fff y_max=0x7fff buttons=5"
        self.assertIsNotNone(validate(good(pready=small), VALUES))
        two = "port=5 slot=1 dci=3 absolute=1 x_max=0x7fff y_max=0x7fff buttons=2"
        self.assertIsNotNone(validate(good(pready=two), VALUES))

    def test_the_keyboard_only_ending_and_returning_are_forbidden(self):
        for row in ("WOLFOS_DESKTOP_USB_KEEP_WAIT reports=27 messages=27",
                    "WOLFOS_DESKTOP_USB_KEPT usage=0x04", "WOLFOS_BOOT_OK",
                    "WOLFOS_XHCI_TYPE_WAIT port=7 slot=2 dci=3 vector=0x44",
                    "WOLFOS_DESKTOP_USB_FAIL reason=x", "WOLFOS_DESKTOP_LIVE_FAIL stage=x"):
            self.assertIsNotNone(validate(good(extra=[row]), VALUES), row)

    def test_order(self):
        rows = good().split("\r\n")
        at = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_DESKTOP_POINTER_KEY"))
        rows[at], rows[at - 1] = rows[at - 1], rows[at]
        self.assertIsNotNone(validate("\r\n".join(rows), VALUES))
        rows = good().split("\r\n")
        at = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_DESKTOP_POINTER_CLICK n=2"))
        rows[at], rows[at + 1] = rows[at + 1], rows[at]
        self.assertIsNotNone(validate("\r\n".join(rows), VALUES))


if __name__ == "__main__":
    unittest.main()
