"""Strict evidence tests for the live PS/2 desktop terminal smoke."""
import unittest
from qemu_desktop_terminal_live_smoke import READY, SOURCE, fnv, pattern, published, validate

VALUES = published(SOURCE.read_text())
KEYS = VALUES["LIVE_KEYS"]


def ok_line(irqs=28, eois=28, **override):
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
    return ("WOLFOS_DESKTOP_LIVE_OK keyboard=ps2-irq1 layout=tr-q "
            + " ".join(f"{k}={v}" for k, v in fields.items()))


def good(**override):
    rows = ["WOLFOS_PMM_OK free_frames=1", "WOLFOS_BOOT_OK", READY]
    rows += [f"WOLFOS_DESKTOP_TYPED reads={n}" for n in range(1, len(KEYS) + 1)]
    rows.append(ok_line(**override))
    return "\r\n".join(rows) + "\r\n"


class LiveDesktopTerminalEvidenceTests(unittest.TestCase):
    def test_realistic_success(self):
        self.assertTrue(validate(good(), VALUES))

    def test_constants_are_published_once(self):
        self.assertEqual(set(VALUES), {"LIVE_FNV", "LIVE_WRITTEN", "LIVE_REPAINTS",
                                       "LIVE_READ", "LIVE_KEYS"})
        self.assertEqual(VALUES["LIVE_READ"], "İş günü@x\x7f\r".encode("utf-8"))
        self.assertEqual(KEYS[0], "shift-apostrophe")
        self.assertEqual(KEYS[-1], "ret")
        self.assertIn("alt_r-q", KEYS)
        self.assertNotEqual(VALUES["LIVE_FNV"], 0)
        with self.assertRaises(ValueError):
            published("pub const LIVE_FNV: u64 = 0x1;")

    def test_keys_must_match_their_declared_count(self):
        source = SOURCE.read_text().replace('"spc",', "", 1)
        with self.assertRaises(ValueError):
            published(source)

    def test_every_checksum_and_count_must_match(self):
        for field in ("image_fnv", "full_fnv", "scanout_fnv", "read_fnv"):
            self.assertFalse(validate(good(**{field: "0x0000000000000001"}), VALUES), field)
        for field, value in (("reads", 10), ("read", 14), ("repaints", 13), ("written", 1),
                             ("dropped", 1), ("match", 0), ("restored", 0), ("native_accel", 1)):
            self.assertFalse(validate(good(**{field: value}), VALUES), field)

    def test_irqs_must_all_be_acknowledged_and_cover_every_key(self):
        self.assertTrue(validate(good(irqs=30, eois=30), VALUES))
        self.assertFalse(validate(good(irqs=28, eois=27), VALUES))
        self.assertFalse(validate(good(irqs=21, eois=21), VALUES))

    def test_marker_required_once(self):
        text = good()
        self.assertFalse(validate(text.replace("WOLFOS_DESKTOP_LIVE_OK", "WOLFOS_X"), VALUES))
        self.assertFalse(validate(text + ok_line() + "\r\n", VALUES))

    def test_every_read_reported_in_order(self):
        text = good()
        self.assertFalse(validate(text.replace("reads=3\r\n", "reads=4\r\n", 1), VALUES))
        self.assertFalse(validate(text.replace("WOLFOS_DESKTOP_TYPED reads=5\r\n", ""), VALUES))

    def test_ready_before_typing_and_ok_last(self):
        rows = good().split("\r\n")
        moved = [rows[0], rows[1]] + rows[3:-2] + [rows[2]] + rows[-2:]
        self.assertFalse(validate("\r\n".join(moved), VALUES))
        rows = good().split("\r\n")
        swapped = rows[:-3] + [rows[-2], rows[-3], ""]
        self.assertFalse(validate("\r\n".join(swapped), VALUES))

    def test_failure_lines_invalidate_success(self):
        for flag in ("WOLFOS_DESKTOP_LIVE_FAIL stage=key", "WOLFOS_PANIC", "WOLFOS_GPU_DRIVER_LOADED"):
            self.assertFalse(validate(good() + flag + "\r\n", VALUES), flag)

    def test_pattern_leaves_only_irq_counts_open(self):
        self.assertEqual(pattern(VALUES).groups, 2)


if __name__ == "__main__":
    unittest.main()
