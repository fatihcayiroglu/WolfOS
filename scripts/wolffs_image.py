"""Files in and out of a disk image with a WolfFS volume, through the
kernel's own code built for the host (`wolffs_image_host.rs`, ADR-0456)."""
from __future__ import annotations

from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent.parent


class Volume:
    """The volume on `image`, a raw disk with blocks of 512 bytes. Not while
    an emulator has the disk."""

    def __init__(self, image: Path, work: Path):
        self.image, self.work, self.host = image, work, work / "wolffs_image_host"

        def build(source: str, output: Path, *flags: str) -> None:
            subprocess.run(["rustc", "--edition=2024", "-O", "-L", str(work), str(ROOT / source), "-o", str(output), *flags],
                           check=True)

        library = ("--crate-type", "lib", "--crate-name")
        # The model holds what a file may be named.
        build("model/src/lib.rs", work / "libwolfos_model.rlib", *library, "wolfos_model")
        build("kernel/src/wolffs.rs", work / "libwolffs.rlib", *library, "wolffs", "--cfg", "wolfos_desktop", "--cfg",
              "wolffs_writer", "--extern", "wolfos_model")
        build("scripts/wolffs_image_host.rs", self.host, "--extern", "wolffs")

    def run(self, *words: str) -> str:
        done = subprocess.run([str(self.host), str(self.image), *words], capture_output=True, text=True)
        if done.returncode:
            raise ValueError(f"{' '.join(words)} on the volume: {done.stderr.strip()}")
        return done.stdout

    def format(self) -> None:
        self.run("format")

    def mkdir(self, path: str) -> None:
        self.run("mkdir", path)

    def many(self, folder: str, count: int) -> None:
        """So many files in `folder`, `file00000` and on, each holding its name."""
        self.run("many", folder, str(count))

    def check(self) -> int:
        """Every file is read; how many entries there are."""
        return int(self.run("check"))

    def put(self, path: str, contents: bytes) -> None:
        file = self.work / "put"
        file.write_bytes(contents)
        self.run("put", path, str(file))

    def get(self, path: str) -> bytes:
        file = self.work / "get"
        self.run("get", path, str(file))
        return file.read_bytes()
