"""Strict evidence tests for the QEMU desktop terminal smoke."""
import unittest
import qemu_terminal_smoke as terminal
from qemu_desktop_terminal_smoke import (SOURCE, fnv, marker, published, rust_bytes,
                                         validate)
from test_qemu_terminal_smoke import GOOD as BASE_GOOD, MARKER as TERMINAL

VALUES = published(SOURCE.read_text())
TERMINAL_VALUES = terminal.published(terminal.SOURCE.read_text())
MARKER = marker(VALUES)
GOOD = BASE_GOOD.replace(TERMINAL, TERMINAL + "\n" + MARKER)


class DesktopTerminalEvidenceTests(unittest.TestCase):
    def check(self, output, exit_code=33, values=VALUES):
        return validate(output, exit_code, values, TERMINAL_VALUES)

    def test_realistic_success(self):
        self.assertNotEqual(GOOD, BASE_GOOD)
        self.assertTrue(self.check(GOOD))

    def test_constants_are_published_once(self):
        self.assertEqual(set(VALUES), {"FNV", "WRITTEN", "REPAINTS", "READ"})
        self.assertEqual(VALUES["READ"], "İş çağıx\x7f\r".encode("utf-8"))
        self.assertGreater(VALUES["WRITTEN"], 320 * 200)
        self.assertNotEqual(VALUES["FNV"], 0)
        with self.assertRaises(ValueError):
            published("pub const FNV: u64 = 0x1;")

    def test_rust_literals_and_fnv(self):
        self.assertEqual(rust_bytes(r"a\x7f\r\n\\\""), b"a\x7f\r\n\\\"")
        self.assertEqual(rust_bytes("ğ"), "ğ".encode("utf-8"))
        with self.assertRaises(ValueError):
            rust_bytes(r"\u{1}")
        self.assertEqual(fnv(b""), 0xcbf29ce484222325)
        self.assertEqual(fnv(b"a"), 0xaf63dc4c8601ec8c)

    def test_marker_required(self):
        self.assertFalse(self.check(BASE_GOOD))

    def test_duplicate_marker(self):
        self.assertFalse(self.check(GOOD + MARKER + "\n"))

    def test_wrong_exit(self):
        self.assertFalse(self.check(GOOD, 0))

    def test_every_field_must_match(self):
        for field in ("screen=", "at=", "read=", "read_fnv=0x", "repaints=", "written=",
                      "image_fnv=0x", "full_fnv=0x", "scanout_fnv=0x", "match=",
                      "restored="):
            start = MARKER.index(field) + len(field)
            digit = MARKER[start]
            changed = MARKER[:start] + ("7" if digit != "7" else "6") + MARKER[start + 1:]
            self.assertFalse(self.check(GOOD.replace(MARKER, changed)), field)
        self.assertFalse(self.check(GOOD.replace("layout=tr-q", "layout=us")))

    def test_each_checksum_must_equal_the_published_one(self):
        for name in ("image_fnv", "full_fnv", "scanout_fnv"):
            line = MARKER.replace(f"{name}={VALUES['FNV']:#018x}",
                                  f"{name}={VALUES['FNV'] ^ 1:#018x}")
            self.assertNotEqual(line, MARKER)
            self.assertFalse(self.check(GOOD.replace(MARKER, line)), name)

    def test_other_published_values_are_not_accepted(self):
        for name in ("FNV", "WRITTEN", "REPAINTS"):
            other = dict(VALUES, **{name: VALUES[name] + 1})
            self.assertFalse(self.check(GOOD, values=other), name)
        other = dict(VALUES, READ=VALUES["READ"] + b"x")
        self.assertFalse(self.check(GOOD, values=other))

    def test_native_acceleration_claim_forbidden(self):
        self.assertFalse(self.check(GOOD.replace(MARKER, MARKER.replace(
            "native_accel=0", "native_accel=1"))))
        self.assertFalse(self.check(GOOD + "WOLFOS_GPU_DRIVER_LOADED\n"))

    def test_failure_lines_invalidate_success(self):
        for line in ("WOLFOS_DESKTOP_TERMINAL_FAIL stage=compare",
                     "WOLFOS_DESKTOP_TERMINAL_TEST_FAILED", "WOLFOS_PANIC"):
            self.assertFalse(self.check(GOOD + line + "\n"), line)

    def test_order_after_terminal_and_before_framebuffer_text(self):
        rows = GOOD.splitlines()
        ours = rows.index(MARKER)
        term = rows.index(TERMINAL)
        swapped = list(rows)
        swapped[ours], swapped[term] = swapped[term], swapped[ours]
        self.assertFalse(self.check("\n".join(swapped) + "\n"))
        fb = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_FB_TEXT_OK "))
        swapped = list(rows)
        swapped[ours], swapped[fb] = swapped[fb], swapped[ours]
        self.assertFalse(self.check("\n".join(swapped) + "\n"))

    def test_terminal_proof_still_required(self):
        self.assertFalse(self.check(GOOD.replace(TERMINAL + "\n", "")))


if __name__ == "__main__":
    unittest.main()
