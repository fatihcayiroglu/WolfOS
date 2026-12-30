"""Make a folder of programs from packages as Ubuntu published them (ADR-0563).

Every package has to be, byte for byte, the one that was first looked at. The folder is
what is `/` for the programs, with the C library, a font, the keyboards and a shell from
the same packages. They only ever run inside WolfOS.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from linux_programs import LOADER, POOL, libraries
from windows_programs import checked, fetch

LIBRARIES = ("usr/lib/x86_64-linux-gnu", "lib/x86_64-linux-gnu")
FONTS = """<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig><dir>/usr/share/fonts</dir><cachedir>/tmp/fonts</cachedir></fontconfig>
"""


def packages(rows: Path) -> list[tuple[str, str]]:
    """SHA-256 and place of each."""
    lines = [line.split() for line in rows.read_text().splitlines() if not line.startswith("#")]
    return [(sha256, place) for sha256, place in lines]


def closure(root: Path, programs: list[Path]) -> dict[str, Path]:
    """Every library the programs name, and what those name: only the packages' own."""
    found: dict[str, Path] = {}
    left = list(programs)
    while left:
        for name in libraries(left.pop()):
            if name not in found:
                place = next((path for folder in LIBRARIES if (path := root / folder / name).exists()), None)
                if place is None:
                    raise ValueError(f"no package has {name}")
                found[name] = place.resolve()
                left.append(found[name])
    return found


class Folder:
    """The folder `out`, from what the packages have in `root`."""

    def __init__(self, root: Path, out: Path):
        self.root, self.out = root, out

    def put(self, place: str, content: bytes) -> None:
        (self.out / place).parent.mkdir(parents=True, exist_ok=True)
        (self.out / place).write_bytes(content)

    def copy(self, place: str, to: str | None = None) -> None:
        self.put(to or place, (self.root / place).read_bytes())

    def copy_all(self, place: str) -> None:
        for path in sorted((self.root / place).rglob("*")):
            if path.is_file():
                self.copy(str(path.relative_to(self.root)))

    def programs(self, programs: dict[str, str], plugins: tuple[str, ...] = ()) -> None:
        """Programs by their names in /bin, plugins where they were, and every library."""
        for name, place in programs.items():
            self.copy(place, f"bin/{name}")
        for place in plugins:
            self.copy(place)
        for name, path in closure(self.root, [self.root / place for place in (*programs.values(), *plugins)]).items():
            self.put(LOADER.strip("/") if name == Path(LOADER).name else f"lib/x86_64-linux-gnu/{name}", path.read_bytes())

    def basics(self, *fonts: str) -> None:
        """What every program with windows asks for."""
        for folder in ("rules", "keycodes", "types", "compat", "symbols"):
            for path in sorted((self.root / "usr/share/X11/xkb" / folder).iterdir()):
                if path.is_file():
                    self.copy(str(path.relative_to(self.root)))
        self.copy_all("usr/lib/locale/C.utf8")
        for font in fonts:
            self.copy(f"usr/share/fonts/truetype/dejavu/{font}", f"usr/share/fonts/{font}")
        self.put("etc/fonts/fonts.conf", FONTS.encode())
        for folder in ("home", "tmp", "run"):
            (self.out / folder).mkdir(exist_ok=True)


def main(what: str, listed: Path, arrange) -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    try:
        rows = packages(listed)
        with tempfile.TemporaryDirectory(prefix="wolfos-packages-") as tmp:
            root = Path(tmp) / "root"
            root.mkdir()
            with ThreadPoolExecutor(6) as pool:
                contents = pool.map(lambda row: checked(fetch(f"{POOL}/{row[1]}"), row[0], None), rows)
                for number, content in enumerate(contents):
                    package = Path(tmp) / f"{number}.deb"
                    package.write_bytes(content)
                    subprocess.run(["dpkg-deb", "-x", str(package), str(root)], check=True)
            shutil.rmtree(out, ignore_errors=True)
            arrange(Folder(root, out))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    files = [path for path in out.rglob("*") if path.is_file()]
    print(f"{what} programs in {out}: {len(files)} files of {sum(path.stat().st_size for path in files) >> 20} MiB from {len(rows)} packages")
    return 0
