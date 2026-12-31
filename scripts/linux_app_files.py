#!/usr/bin/env python3
"""Make a folder of Linux programs as people get them (ADR-0570, ADR-0571, ADR-0577).

Packages as Ubuntu published them, in `debs`; some as Fedora did, in `rpms`; the AppImage of Neovim as its authors
published it; and two versions of a package of our own, made by Debian's own tool. They
only ever run inside WolfOS.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from linux_packages import packages
from linux_programs import POOL
from windows_programs import checked, fetch

LISTED = Path(__file__).with_name("linux_deb_packages.txt")
FEDORA = Path(__file__).with_name("linux_rpm_packages.txt")
FEDORAS = "https://archives.fedoraproject.org/pub/archive/fedora/linux/releases/40/Everything/x86_64/os/Packages"
NVIM = ("https://github.com/neovim/neovim/releases/download/v0.10.4/nvim-linux-x86_64.appimage",
        "d1b1488ef6a970dc3a2826b788d31d81b2f308ad42ef70ed62d35d0bf6189336")
CONTROL = """Package: wolf-poem
Version: {version}
Architecture: all
Maintainer: WolfOS Contributors <nobody@example.invalid>
Depends: bash (>= 5), coreutils
Description: says a poem
 It is only here to be installed, upgraded and removed.
"""
ENTRY = r"""[Desktop Entry]
Type=Application
Name=Poem Reader
Name[tr]=Şiir Okuyucu
Exec=bash -c "wolf-poem | tee \\"/home/from menu\\"" %U
"""
SCRIPT = """#!/bin/bash
. /etc/wolf-poem.conf
head -n "$lines" /usr/share/wolf-poem/poem{version} | tr a-z A-Z
"""


def own(out: Path, version: str, packed: str, lines: int) -> None:
    """Our package: a program that is a script, a text, a link and a setting."""
    with tempfile.TemporaryDirectory(prefix="wolfos-deb-") as tmp:
        root = Path(tmp)
        for name, text in {
            "DEBIAN/control": CONTROL.format(version=version), "DEBIAN/conffiles": "/etc/wolf-poem.conf\n", "DEBIAN/postinst": "#!/bin/sh\nexit 1\n",
            "etc/wolf-poem.conf": f"lines={lines}\n", "usr/bin/wolf-poem": SCRIPT.format(version=version),
            f"usr/share/wolf-poem/poem{version}": f"ay {version}\nkar\norman\n",
        }.items():
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(text)
        (root / "usr/share/applications").mkdir()
        (root / "usr/share/applications/org.wolfos.poem.desktop").write_text(ENTRY)
        (root / "usr/share/wolf-poem/şiir").symlink_to(f"poem{version}")
        for name in ("DEBIAN/postinst", "usr/bin/wolf-poem"):
            (root / name).chmod(0o755)
        subprocess.run(["dpkg-deb", "--root-owner-group", f"-Z{packed}", "-b", str(root), str(out)], check=True, capture_output=True)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    try:
        shutil.rmtree(out, ignore_errors=True)
        for name in ("debs", "rpms"):
            (out / name).mkdir(parents=True)
        rows = [(f"{POOL}/{place}", sha256, f"debs/{Path(place).name}") for sha256, place in packages(LISTED)]
        rows += [(f"{FEDORAS}/{place}", sha256, f"rpms/{Path(place).name}") for sha256, place in packages(FEDORA)] + [(*NVIM, "nvim.appimage")]
        with ThreadPoolExecutor(6) as pool:
            for (_, _, name), content in zip(rows, pool.map(lambda row: checked(fetch(row[0]), row[1], None), rows)):
                (out / name).write_bytes(content)
        own(out / "poem1.deb", "1", "xz", 1)
        own(out / "poem2.deb", "2", "gzip", 2)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print(f"Linux programs in {out}: {len(rows) - 1} packages, one AppImage and one package of our own")
    return 0


if __name__ == "__main__":
    sys.exit(main())
