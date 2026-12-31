#!/usr/bin/env python3
"""Put two Qt 5 programs, with all they need, into a folder (ADR-0566).

SpeedCrunch, a calculator, and Qt's own example of an editor are as Ubuntu published them,
and so is everything they need (`linux_packages.py`).
"""
from __future__ import annotations

from pathlib import Path

from linux_packages import Folder, main

PACKAGES = Path(__file__).resolve().parent / "linux_qt_packages.txt"
QT = "usr/lib/x86_64-linux-gnu/qt5"
PROGRAMS = {"speedcrunch": "usr/bin/speedcrunch", "textedit": f"{QT}/examples/widgets/richtext/textedit/textedit", "sh": "usr/bin/dash"}
# What Qt opens by itself: windows by Wayland, and a kind of picture.
PLUGINS = tuple(f"{QT}/plugins/{name}" for name in (
    "platforms/libqwayland-generic.so", "wayland-shell-integration/libxdg-shell.so",
    "imageformats/libqjpeg.so"))
# As every desktop says it to its programs. What they complain of is kept.
START = 'export QT_QPA_PLATFORM=wayland\n"$1" 2>"/$1.said"\necho "$?" >>"/$1.said"\n'


def arrange(folder: Folder) -> None:
    """The folder, from what the packages have."""
    folder.programs(PROGRAMS, PLUGINS)
    folder.basics("DejaVuSans.ttf", "DejaVuSansMono.ttf")
    folder.put("start.sh", START.encode())


if __name__ == "__main__":
    raise SystemExit(main("Qt", PACKAGES, arrange))
