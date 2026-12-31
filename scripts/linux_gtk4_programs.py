#!/usr/bin/env python3
"""Put a GTK 4 program, with all it needs, into a folder (ADR-0579).

`gtk4-widget-factory` shows all of GTK's controls. It is as Ubuntu published it, and so is
everything it needs (`linux_packages.py`). GTK draws with the processor here: it finds
neither OpenGL nor Vulkan, and falls back by itself.
"""
from __future__ import annotations

from pathlib import Path

from linux_packages import Folder, main

PACKAGES = Path(__file__).resolve().parent / "linux_gtk4_packages.txt"
PROGRAMS = {"gtk4-widget-factory": "usr/bin/gtk4-widget-factory",
            "glib-compile-schemas": "usr/lib/x86_64-linux-gnu/glib-2.0/glib-compile-schemas", "sh": "usr/bin/dash"}
SCHEMAS = "usr/share/glib-2.0/schemas"
# What it complains of is kept.
START = '"$@" 2>"/$1.said"\necho "$?" >>"/$1.said"\n'


def arrange(folder: Folder) -> None:
    """The folder, from what the packages have."""
    folder.programs(PROGRAMS)
    folder.basics("DejaVuSans.ttf")
    for path in sorted((folder.root / SCHEMAS).glob("org.gtk.gtk4.Settings.*.gschema.xml")):
        folder.copy(f"{SCHEMAS}/{path.name}")
    for path in sorted((folder.root / SCHEMAS).glob("org.gtk.Demo4.gschema.xml")):
        folder.copy(f"{SCHEMAS}/{path.name}")
    folder.copy("usr/share/icons/hicolor/index.theme")
    folder.put("start.sh", START.encode())


if __name__ == "__main__":
    raise SystemExit(main("GTK 4", PACKAGES, arrange))
