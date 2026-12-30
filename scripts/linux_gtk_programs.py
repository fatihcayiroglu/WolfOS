#!/usr/bin/env python3
"""Put two GTK 3 programs, with all they need, into a folder (ADR-0563).

`l3afpad`, an editor, and `gtk3-widget-factory`, which shows all of GTK's controls, are as
Ubuntu published them, and so are their libraries, the C library among them, a font, the
keyboards and a shell: every package has to be, byte for byte, the one that was first
looked at. The folder is what is `/` for them. They only ever run inside WolfOS.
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

PACKAGES = Path(__file__).resolve().parent / "linux_gtk_packages.txt"
LIBRARIES = ("usr/lib/x86_64-linux-gnu", "lib/x86_64-linux-gnu")
PROGRAMS = {"l3afpad": "usr/bin/l3afpad", "gtk3-widget-factory": "usr/bin/gtk3-widget-factory",
            "glib-compile-schemas": "usr/lib/x86_64-linux-gnu/glib-2.0/glib-compile-schemas", "sh": "usr/bin/dash"}
SCHEMAS = "usr/share/glib-2.0/schemas"
CURSORS = ("default", "text", "pointer", "progress", "col-resize")
FONTS = """<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig><dir>/usr/share/fonts</dir><cachedir>/tmp/fonts</cachedir></fontconfig>
"""
# What tells a picture from a text: a PNG by its first bytes, others by their names.
MAGIC = b"MIME-Magic\0\n[50:image/png]\n>0=\0\x08\x89PNG\r\n\x1a\n\n"
GLOBS = "50:image/png:*.png\n50:text/plain:*.txt\n"
# The editor's complaints are kept.
EDIT = "l3afpad 2>/edit.said\necho \"$?\" >>/edit.said\n"


def packages() -> list[tuple[str, str]]:
    """SHA-256 and place of each."""
    rows = [line.split() for line in PACKAGES.read_text().splitlines() if not line.startswith("#")]
    return [(sha256, place) for sha256, place in rows]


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


def arrange(root: Path, out: Path) -> None:
    """The folder, from what the packages have."""
    def put(place: str, content: bytes) -> None:
        (out / place).parent.mkdir(parents=True, exist_ok=True)
        (out / place).write_bytes(content)

    for name, place in PROGRAMS.items():
        put(f"bin/{name}", (root / place).read_bytes())
    for name, path in closure(root, [root / place for place in PROGRAMS.values()]).items():
        put(LOADER.strip("/") if name == Path(LOADER).name else f"lib/x86_64-linux-gnu/{name}", path.read_bytes())
    share = root / "usr/share"
    # WolfFS has names of at most 32 bytes, and any name does for these.
    for path in sorted((root / SCHEMAS).glob("org.gtk.Settings.*.gschema.xml")):
        put(f"{SCHEMAS}/{path.name.removeprefix('org.gtk.Settings.')}", path.read_bytes())
    for folder in ("rules", "keycodes", "types", "compat", "symbols"):
        for path in sorted((share / "X11/xkb" / folder).iterdir()):
            if path.is_file():
                put(f"usr/share/X11/xkb/{folder}/{path.name}", path.read_bytes())
    for path in sorted((root / "usr/lib/locale/C.utf8").rglob("*")):
        if path.is_file():
            put(str(path.relative_to(root)), path.read_bytes())
    for name in CURSORS:
        put(f"usr/share/icons/default/cursors/{name}", (share / "icons/Adwaita/cursors" / name).read_bytes())
    put("usr/share/fonts/DejaVuSans.ttf", (share / "fonts/truetype/dejavu/DejaVuSans.ttf").read_bytes())
    put("usr/share/icons/hicolor/index.theme", (share / "icons/hicolor/index.theme").read_bytes())
    put("usr/share/pixmaps/l3afpad.png", (share / "pixmaps/l3afpad.png").read_bytes())
    put("etc/fonts/fonts.conf", FONTS.encode())
    put("usr/share/mime/magic", MAGIC)
    put("usr/share/mime/globs2", GLOBS.encode())
    put("edit.sh", EDIT.encode())
    for folder in ("home", "tmp", "run"):
        (out / folder).mkdir(exist_ok=True)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    try:
        rows = packages()
        with tempfile.TemporaryDirectory(prefix="wolfos-gtk-") as tmp:
            root = Path(tmp) / "root"
            root.mkdir()
            with ThreadPoolExecutor(6) as pool:
                contents = pool.map(lambda row: checked(fetch(f"{POOL}/{row[1]}"), row[0], None), rows)
                for number, content in enumerate(contents):
                    package = Path(tmp) / f"{number}.deb"
                    package.write_bytes(content)
                    subprocess.run(["dpkg-deb", "-x", str(package), str(root)], check=True)
            shutil.rmtree(out, ignore_errors=True)
            arrange(root, out)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    files = [path for path in out.rglob("*") if path.is_file()]
    print(f"GTK programs in {out}: {len(files)} files of {sum(path.stat().st_size for path in files) >> 20} MiB from {len(rows)} packages")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
