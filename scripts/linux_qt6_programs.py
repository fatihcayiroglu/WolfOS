#!/usr/bin/env python3
"""Put two Qt 6 programs, with all they need, into a folder (ADR-0579).

Qt's own example of an editor, which writes PDF files, and qpdfview, which shows them, are as
Ubuntu published them, and so is everything they need (`linux_packages.py`).
"""
from __future__ import annotations

from pathlib import Path

from linux_packages import Folder, main

PACKAGES = Path(__file__).resolve().parent / "linux_qt6_packages.txt"
QT = "usr/lib/x86_64-linux-gnu/qt6"
PROGRAMS = {"qpdfview": "usr/bin/qpdfview", "textedit": f"{QT}/examples/widgets/richtext/textedit/textedit", "sh": "usr/bin/dash"}
# What they open by themselves: windows by Wayland, two kinds of pictures, a small
# database, and the part of qpdfview that reads PDF.
PLUGINS = (*(f"{QT}/plugins/{name}" for name in (
    "platforms/libqwayland-generic.so", "wayland-shell-integration/libxdg-shell.so",
    "imageformats/libqjpeg.so", "iconengines/libqsvgicon.so", "sqldrivers/libqsqlite.so")),
    "usr/lib/qpdfview/libqpdfview_pdf.so")
# As every desktop says it to its programs. What they complain of is kept.
START = 'export QT_QPA_PLATFORM=wayland\n"$@" 2>"/$1.said"\necho "$?" >>"/$1.said"\n'


def arrange(folder: Folder) -> None:
    """The folder, from what the packages have."""
    folder.programs(PROGRAMS, PLUGINS)
    folder.basics("DejaVuSans.ttf", "DejaVuSansMono.ttf")
    # By this Qt knows what a file is.
    folder.copy("usr/share/mime/packages/freedesktop.org.xml")
    folder.put("start.sh", START.encode())


if __name__ == "__main__":
    raise SystemExit(main("Qt 6", PACKAGES, arrange))
