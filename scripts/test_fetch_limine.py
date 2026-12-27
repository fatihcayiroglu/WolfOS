"""The bootloader fetch accepts only the pinned commit, from any source."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from fetch_limine import fetch


def git(where, *args):
    return subprocess.run(["git", "-C", str(where), "-c", "user.name=t", "-c", "user.email=t@t",
                           "-c", "commit.gpgsign=false", *args],
                          check=True, capture_output=True, text=True).stdout.strip()


class FetchLimine(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        root = Path(self.dir.name)
        self.good, self.other, self.out = root / "good", root / "other", root / "limine"
        for repo, text in ((self.good, "pinned"), (self.other, "other")):
            repo.mkdir()
            git(repo, "init", "-q")
            (repo / "limine.c").write_text(text)
            git(repo, "add", ".")
            git(repo, "commit", "-qm", text)
        self.pin = git(self.good, "rev-parse", "HEAD")

    def test_first_source_and_mirror(self):
        self.assertEqual(fetch(self.pin, [str(self.good)], self.out), str(self.good))
        self.assertEqual((self.out / "limine.c").read_text(), "pinned")
        mirror = self.out.with_name("second")
        sources = [str(self.out.with_name("missing")), str(self.other), str(self.good)]
        self.assertEqual(fetch(self.pin, sources, mirror, pause=0), str(self.good))

    def test_a_dropped_transfer_is_retried(self):
        drops = [1]

        def run(*args, timeout):
            if "fetch" in args and drops:
                drops.pop()
                return subprocess.CompletedProcess(args, 128, "early EOF")
            return subprocess.run(["git", *args], text=True, capture_output=True)
        fetch(self.pin, [str(self.good)], self.out, pause=0, run=run)
        self.assertFalse(drops)

    def test_other_content_is_refused_and_leaves_nothing(self):
        with self.assertRaises(OSError):
            fetch(self.pin, [str(self.other)], self.out, attempts=2, pause=0)

        def lies(*args, timeout):
            return subprocess.CompletedProcess(args, 0, "0" * 40)
        with self.assertRaises(OSError):
            fetch(self.pin, [str(self.good)], self.out, attempts=1, pause=0, run=lies)
        self.assertEqual([p.name for p in self.out.parent.iterdir() if "limine" in p.name], [])

    def test_a_pin_is_a_full_commit_and_nothing_is_overwritten(self):
        for pin in ("v10.x-binary", self.pin[:12], self.pin.upper() + "0"):
            with self.assertRaises(ValueError):
                fetch(pin, [str(self.good)], self.out)
        with self.assertRaises(ValueError):
            fetch(self.pin, [], self.out)
        self.out.mkdir()
        with self.assertRaises(ValueError):
            fetch(self.pin, [str(self.good)], self.out)


if __name__ == "__main__":
    unittest.main()
