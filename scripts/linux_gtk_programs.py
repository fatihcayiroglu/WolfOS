#!/usr/bin/env python3
"""Put two GTK 3 programs, with all they need, into a folder (ADR-0563).

`l3afpad`, an editor, and `gtk3-widget-factory`, which shows all of GTK's controls, are as
Ubuntu published them, and so is everything they need (`linux_packages.py`).
"""
from __future__ import annotations

from pathlib import Path

from linux_packages import Folder, main

PACKAGES = Path(__file__).resolve().parent / "linux_gtk_packages.txt"
PROGRAMS = {"l3afpad": "usr/bin/l3afpad", "gtk3-widget-factory": "usr/bin/gtk3-widget-factory",
            "glib-compile-schemas": "usr/lib/x86_64-linux-gnu/glib-2.0/glib-compile-schemas", "sh": "usr/bin/dash"}
# How GTK prints: by CUPS, which is WolfLinux itself (ADR-0586), and into files.
PRINTS = tuple(f"usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/printbackends/libprintbackend-{name}.so" for name in ("cups", "file"))
SCHEMAS = "usr/share/glib-2.0/schemas"
CURSORS = ("default", "text", "pointer", "progress", "col-resize")
# What tells a picture from a text: a PNG by its first bytes, others by their names.
MAGIC = b"MIME-Magic\0\n[50:image/png]\n>0=\0\x08\x89PNG\r\n\x1a\n\n"
GLOBS = "50:image/png:*.png\n50:text/plain:*.txt\n"
# The editor's complaints are kept.
EDIT = "l3afpad 2>/edit.said\necho \"$?\" >>/edit.said\n"


def arrange(folder: Folder) -> None:
    """The folder, from what the packages have."""
    folder.programs(PROGRAMS, PRINTS)
    folder.basics("DejaVuSans.ttf")
    for path in sorted((folder.root / SCHEMAS).glob("org.gtk.Settings.*.gschema.xml")):
        folder.copy(f"{SCHEMAS}/{path.name}")
    for name in CURSORS:
        folder.copy(f"usr/share/icons/Adwaita/cursors/{name}", f"usr/share/icons/default/cursors/{name}")
    folder.copy("usr/share/icons/hicolor/index.theme")
    folder.copy("usr/share/pixmaps/l3afpad.png")
    folder.put("usr/share/mime/magic", MAGIC)
    folder.put("usr/share/mime/globs2", GLOBS.encode())
    folder.put("edit.sh", EDIT.encode())


if __name__ == "__main__":
    raise SystemExit(main("GTK", PACKAGES, arrange))
