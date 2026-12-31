#!/usr/bin/env python3
"""Files are printed on a printer of the network, without a driver (ADR-0586).

The printer is a program on this machine that speaks the Internet Printing Protocol, and
keeps what it is given. `print` learns of it and prints a PDF, which has to come whole and
with the person's wishes; it says so when the printer gives up, and when there is none.
Then an editor for Linux, as Ubuntu published it, prints what was typed from GTK's own
dialog, by CUPS's own library: that finds the same printer. Programs for Windows find it too,
in 64 bits and in 32, and one that makes PDF files (ADR-0587): `prints.exe`, which is ours,
checks what it is told and prints by GDI, and Notepad2, as it was published, prints from its
own menu. No printer of paper was tried."""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import random
import re
import sys
import tempfile
import time
import zlib

from ipp_printer import Printer
from mac_windows import Window
from protected_desktop_smoke import NETWORK, UNIT_DEVICE, Desktop, nvme
from qemu_desktop_gtk_smoke import compile_settings, still, title
from qemu_desktop_windows_smoke import Person, until
from terminal_keys import begin, finish
from wolffs_image import Volume

# It only has to begin and end as one: nothing here looks into it.
DOCUMENT = b"%PDF-1.4\n" + random.Random(586).randbytes(300_000) + b"\n%%EOF\n"
TYPED = "wolves write "


def command(desktop, words: str, status: int) -> str:
    """Run it to its end: what it said on the serial line."""
    at = len(desktop.output)
    pid = begin(desktop, f"run {words}", "print")
    finish(desktop, at, "print", pid, status)
    return desktop.text()[at:]


def letters(document: bytes) -> set[int]:
    """The letters a PDF's fonts say they have: Cairo puts in only those that are written."""
    found: set[int] = set()
    for part in re.findall(rb"stream\r?\n(.*?)endstream", document, re.DOTALL):
        try:
            content = zlib.decompressobj().decompress(part)
        except zlib.error:
            continue
        for table in re.findall(rb"beginbf(?:char|range)(.*?)endbf", content, re.DOTALL):
            for line in table.strip().splitlines():
                codes = [int(code, 16) for code in re.findall(rb"<([0-9a-fA-F]+)>", line)]
                found |= set(range(codes[-1], codes[-1] + (codes[1] - codes[0] + 1 if len(codes) == 3 else 1)))
    return found


def print_files(desktop, printer: Printer) -> None:
    where = f"ipp://10.0.2.2:{printer.port}/ipp/print"
    command(desktop, "print /siir.pdf", 2)
    command(desktop, f"print add ofis {where}", 0)
    command(desktop, "print add yok ipp://10.0.2.2:1/ipp/print", 4)
    command(desktop, "print", 0)
    command(desktop, "print /siir.pdf copies 2 both gray sheet a5", 0)
    command(desktop, "print /siir.pdf on kim", 2)
    command(desktop, "print /notes.txt", 5)
    printer.gives_up = True
    command(desktop, "print /siir.pdf on ofis", 6)
    printer.gives_up = False
    first, second = printer.jobs
    if first.document != DOCUMENT or second.document != DOCUMENT:
        raise ValueError(f"the printer got {len(first.document)} and {len(second.document)} bytes of {len(DOCUMENT)}")
    if first.about["document-format"] != ["application/pdf"] or first.about["job-name"] != ["siir.pdf"]:
        raise ValueError(f"it was told {first.about}")
    wishes = {"copies": [2], "sides": ["two-sided-long-edge"], "print-color-mode": ["monochrome"], "media": ["iso_a5_148x210mm"]}
    if first.wishes != wishes or second.wishes:
        raise ValueError(f"it was wished {first.wishes} and {second.wishes}")


def print_from_editor(desktop, printer: Printer, folder: Path) -> None:
    before = len(printer.jobs)
    at = len(desktop.output)
    pid = begin(desktop, "run linux l3afpad", "linux")
    title(desktop, "(Untitled)", at)
    window = Window(Person(desktop, folder), 600, 400)
    until("the paper", lambda: window.count((100, 200, 200, 300), "ffffff") == 100 * 100)
    with window.changes("what is typed", (0, 26, 300, 60)):
        window.write(TYPED)
    window.press("ctrl", "p")
    title(desktop, "Print", at)
    dialog = Window(window.person, 663, 516, 109, 126)
    # GTK learns of the printer and chooses it, as the usual one: below "Print to File".
    until("the printer", lambda: dialog.count((200, 100, 600, 118), "3584e4") == 400 * 18)
    still("what it can do", lambda: dialog.part((0, 0, 663, 516)), lambda _: True)
    with dialog.changes("the number of copies", (468, 360, 512, 385)):
        dialog.click(564, 372)
    dialog.click(603, 486)
    until("a job", lambda: len(printer.jobs) == before + 1 and printer.jobs[-1].state() == 9)
    window.press("ctrl", "q")
    window.press("alt", "n")
    finish(desktop, at, "linux", pid, 0)


def pictures(document: bytes) -> list[tuple[int, int, int, bytes]]:
    """Of a PDF made of them: each one's width, height, bytes a pixel, and pixels."""
    found = []
    for head, kind in re.findall(rb"/Subtype/Image(.*?)/ColorSpace/Device(Gray|RGB)", document):
        wide, high = (int(number) for number in re.findall(rb"\d+", head))
        at = document.index(b"stream\n", document.index(head)) + 7
        pixels = zlib.decompressobj().decompress(document[at:])
        each = 1 if kind == b"Gray" else 3
        if len(pixels) != wide * high * each:
            raise ValueError(f"a picture of {wide} by {high} has {len(pixels)} bytes")
        found.append((wide, high, each, pixels))
        document = document[at:]
    return found


def windows(desktop, printer: Printer, folder: Path, name: str) -> None:
    before = len(printer.jobs)
    at = len(desktop.output)
    finish(desktop, at, name, begin(desktop, f"run {name} prints{name[3:]}", name), 0)
    # What it was let go of never came, or ended unfinished.
    if len(printer.jobs) != before + 1:
        raise ValueError(f"{name}: {len(printer.jobs) - before} jobs")
    job = printer.jobs[-1]
    wishes = {"copies": [3], "media": ["iso_a5_148x210mm"], "sides": ["one-sided"], "print-color-mode": ["monochrome"]}
    if job.wishes != wishes or job.about["job-name"] != ["Mektup"]:
        raise ValueError(f"{name}: wished {job.wishes} for {job.about}")
    (wide, high, each, pixels), = pictures(job.document)
    if (wide, high, each) != (1748, 2480, 1) or not 1000 < pixels.count(0) < 20000:
        raise ValueError(f"{name}: a page of {wide} by {high}, {pixels.count(0)} dots of it black")

    at = len(desktop.output)
    pid = begin(desktop, f"run {name} notepad2{name[3:]}", name)
    title(desktop, "Untitled - Notepad2-mod", at)
    person = Person(desktop, folder)
    time.sleep(1)
    person.write("kurt ulur")
    person.press("ctrl", "p")
    title(desktop, "Print", at)
    time.sleep(1)
    person.press("ret")
    until("a job", lambda: len(printer.jobs) == before + 2 and printer.jobs[-1].state() == 9)
    time.sleep(1)
    person.press("alt", "f4")
    title(desktop, "Notepad2-mod", at)
    time.sleep(1)
    person.press("alt", "n")
    finish(desktop, at, name, pid, 0)
    (wide, high, _, pixels), = pictures(printer.jobs[-1].document)
    if (wide, high) != (2480, 3508) or len(set(pixels)) < 3:
        raise ValueError(f"{name}: Notepad2 printed {wide} by {high}")


def run(iso: Path, files: Path, programs: Path, cpus: int) -> str:
    where = f"{cpus} processors"
    with tempfile.TemporaryDirectory(prefix="wolfos-print-") as tmp, Printer() as printer:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(96 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        for name in ("data", "data/linux", "data/win"):
            volume.mkdir(name)
        volume.put("siir.pdf", DOCUMENT)
        volume.put("notes.txt", b"kurt\n")
        for path in sorted(files.rglob("*")):
            place = f"data/linux/{path.relative_to(files)}"
            volume.mkdir(place) if path.is_dir() else volume.put(place, path.read_bytes())
        for place, short in ((programs, ""), (programs / "x86", "32")):
            for name in ("prints", "notepad2"):
                volume.put(f"data/win/{name}{short}.exe", (place / f"{name}.exe").read_bytes())
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), *NETWORK, "-smp", str(cpus), "-m", "1G"])
        desktop.deadline = time.monotonic() + 240
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            for n, name in enumerate(("print", "linux", "win", "win32")):
                desktop.enter(f"net app {name} allow", f"WOLFOS_NET_POLICY network=on apps={n + 1} ")
            print_files(desktop, printer)
            compile_settings(desktop, "run linux glib-compile-schemas /usr/share/glib-2.0/schemas", "linux")
            print_from_editor(desktop, printer, Path(tmp))
            letter = printer.jobs[-1]
            for name in ("win", "win32"):
                windows(desktop, printer, Path(tmp), name)
            text = desktop.text()
            for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
                if bad in text:
                    raise ValueError(f"{where}: {bad} was reported")
            desktop.qmp.execute("quit")
        except BaseException:
            print(desktop.text()[-3000:], printer.wrong, [(job.wishes, job.about, job.document[:20]) for job in printer.jobs], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(f".print-{cpus}.failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
        if printer.wrong:
            raise ValueError(f"{where}: the printer did not understand: {printer.wrong}")
        job = letter
        if not job.document.startswith(b"%PDF-") or b"%%EOF" not in job.document[-10:]:
            raise ValueError(f"{where}: the editor printed {len(job.document)} bytes that begin with {job.document[:9]}")
        if missing := {ord(letter) for letter in TYPED if letter != " "} - letters(job.document):
            raise ValueError(f"{where}: the printed text lacks {''.join(map(chr, missing))}")
        written = pictures(volume.get("data/win/kurt.pdf"))
        if [page[:3] for page in written] != [(3508, 2480, 1), (3508, 2480, 3)]:
            raise ValueError(f"{where}: a program for Windows wrote pages of {[page[:3] for page in written]}")
        wide, _, each, pixels = written[1]
        # Its red circle is 5 to 15 centimetres from the page's corner.
        if [pixels[(y * wide + x) * each:][:3].hex() for x, y in ((1181, 1181), (600, 600))] != ["ff0000", "ffffff"]:
            raise ValueError(f"{where}: the circle is not where it was drawn")
        wishes = {"copies": [2], "sides": ["one-sided"], "media": ["iso_a4_210x297mm"], "print-color-mode": ["color"]}
        if {name: job.wishes.get(name) for name in wishes} != wishes or "job-sheets" in job.wishes:
            raise ValueError(f"{where}: the editor wished {job.wishes}")
    return f"PASS: {where}: a PDF and an editor's text are printed on a printer of the network, with the person's wishes; so are pages of programs for Windows"


def main() -> int:
    if len(sys.argv) != 4:
        print(f"usage: {sys.argv[0]} ISO GTK_PROGRAMS WINDOWS_PROGRAMS", file=sys.stderr)
        return 2
    try:
        with ThreadPoolExecutor(2) as pool:
            for line in pool.map(lambda cpus: run(*map(Path, sys.argv[1:]), cpus), (1, 2)):
                print(line, flush=True)
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
