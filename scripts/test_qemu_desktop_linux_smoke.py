import io
import tarfile
import unittest
import zipfile

from linux_programs import inside
from qemu_desktop_linux_smoke import check, stranger

RUNS = [("linux a", 42), ("linux b", 1)]


def ended(pid: int, code: int, whole: int = 1) -> str:
    return f"WOLFOS_APP_SPAWN name=linux pid={pid} frames=9\r\nWOLFOS_APP_EXIT name=linux pid={pid} exit={code} cpl3=1 frames_freed=9 pmm_no_leak={whole}\r\n"


class LinuxTest(unittest.TestCase):
    def test_every_end_counts(self):
        good = ended(1, 42) + ended(2, 1)
        self.assertIsNone(check(good, RUNS))
        self.assertIn("linux a", check(ended(1, 41) + ended(2, 1), RUNS))
        self.assertIn("linux b", check(ended(1, 42), RUNS))
        self.assertIn("linux b", check(ended(1, 42) + ended(2, 1, 0), RUNS), "frames were lost")
        self.assertIn("3 programs", check(good + ended(3, 0), RUNS))
        # What one starts is not one of them, but it has to end.
        child = "WOLFOS_APP_CHILD pid=2 parent=1\r\n"
        self.assertIsNone(check(ended(1, 42) + child + ended(2, 7) + ended(3, 1), RUNS))
        self.assertIn("processes 2", check(ended(1, 42) + child + ended(2, 7, 0) + ended(3, 1), RUNS))
        self.assertIn("FAULT", check(good + "WOLFOS_APP_FAULT name=linux\r\n", RUNS))

    def test_a_program_is_taken_out_of_its_archive(self):
        place = io.BytesIO()
        with tarfile.open(fileobj=place, mode="w:gz") as archive:
            member = tarfile.TarInfo("a/rg")
            member.size = 4
            archive.addfile(member, io.BytesIO(b"\x7fELF"))
        self.assertEqual(inside(place.getvalue(), "a/rg"), b"\x7fELF")
        self.assertEqual(inside(b"as it is", None), b"as it is")
        other = io.BytesIO()
        with zipfile.ZipFile(other, "w") as archive:
            archive.writestr("ninja", b"\x7fELF")
        self.assertEqual(inside(other.getvalue(), "ninja"), b"\x7fELF")
        with self.assertRaises(KeyError):
            inside(place.getvalue(), "a/fd")

    def test_the_stranger_is_a_program(self):
        self.assertEqual(stranger()[:4], b"\x7fELF")
        self.assertGreater(len(stranger()), 4096)


if __name__ == "__main__":
    unittest.main()
