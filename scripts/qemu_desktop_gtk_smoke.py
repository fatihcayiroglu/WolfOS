#!/usr/bin/env python3
"""GTK 3 programs run on the desktop as Ubuntu published them (WolfLinux, ADR-0563).

One compiles the settings the others read. In the editor a person types, saves the text
by GTK's own dialog, which lists the folder, and closes it: the file is then on the disk,
and the editor complained of nothing. The other shows all of GTK's controls; a switch and
a list are used. On one processor and on two.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import time

from linux_windows import LEFT, TOP, opened
from mac_windows import Window
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_linux_smoke import check
from qemu_desktop_windows_smoke import Person, until
from terminal_keys import finish
from wolffs_image import Volume

SCHEMAS = "linux glib-compile-schemas /usr/share/glib-2.0/schemas"
RUNS = [(SCHEMAS, 0), ("linux sh /edit.sh", 0), ("linux gtk3-widget-factory", 0)]
TEXT = "wolves write"
