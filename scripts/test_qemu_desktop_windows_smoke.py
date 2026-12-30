import hashlib
import io
import unittest
import zipfile

from qemu_desktop_windows_smoke import check
from windows_programs import checked

RUNS = [("win a", 0, [42]), ("win b", 36, [])]


def ended(pid: int, code: int, whole: int = 1, by: str = "win") -> str:
    return f"WOLFOS_APP_EXIT name={by} pid={pid} exit={code} cpl3=1 frames_freed=9 pmm_no_leak={whole}\r\n"


class WindowsTest(unittest.TestCase):
    def test_every_end_counts(self):
        good = ended(2, 42) + ended(1, 0) + ended(3, 36)
        self.assertIsNone(check(good, RUNS))
        # 64-bit Ninja starts 32-bit YASM.
        self.assertIsNone(check(ended(2, 42, by="win32") + ended(1, 0) + ended(3, 36, by="win32"), RUNS))
        self.assertIn("win a", check(ended(2, 41) + ended(1, 0) + ended(3, 36), RUNS))
        self.assertIn("win b", check(ended(2, 42) + ended(1, 0), RUNS))
        self.assertIn("win b", check(ended(2, 42) + ended(1, 0) + ended(3, 36, 0), RUNS), "frames were lost")
        self.assertIn("4 programs", check(good + ended(4, 0), RUNS))
        self.assertIn("FAULT", check(good + "WOLFOS_APP_FAULT name=win\r\n", RUNS))

    def test_only_the_published_bytes_are_taken(self):
        place = io.BytesIO()
        with zipfile.ZipFile(place, "w") as archive:
            archive.writestr("a.exe", b"MZ")
        content = place.getvalue()
        sha256 = hashlib.sha256(content).hexdigest()
        self.assertEqual(checked(content, sha256, "a.exe"), b"MZ")
        self.assertEqual(checked(content, sha256, None), content)
        with self.assertRaises(ValueError):
            checked(content + b"x", sha256, None)


if __name__ == "__main__":
    unittest.main()
