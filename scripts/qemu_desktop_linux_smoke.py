#!/usr/bin/env python3
"""Linux programs run on the desktop (WolfLinux, ADR-0541 to
ADR-0543, ADR-0558).

`check` asks for what Linux programs rely on: once with the C library in it, and
once with the GNU C library beside it, which its own loader finds and places.
`family` does the same for processes: how they begin and end, their pipes, files and
signals; `net` for sockets within the program, `epoll` and timers. A shell runs a script and says what it says on Linux. GNU make and Ninja
each build a program with the assembler and the linker, and run it.
ripgrep and fd search the disk, and jq, which can only run at one address,
reformats a file, all as they were published. A program that breaks its memory
ends alone, and another WolfOS program that is called linux may not do what
linux may. Keys are
typed for `typed`, which asks for what Linux' terminal does with them, and at a
shell, whose programs Ctrl-C ends. Two programs have windows (linux_windows.py). On one processor and on two.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import struct
import sys
import tempfile
import time

from linux_programs import LOADER, OWN, PACKAGED, POEM, PUBLISHED
import linux_windows
import mac_windows
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
import terminal_keys
from wolffs_image import Volume

SOURCE = Path(__file__).resolve().parent.parent / "tests/linux"
PROGRAMS = ["check", "dcheck", "family", "dfamily", "net", "dnet", "typed", "into", "crash", "window", *OWN, *(name for name, *_ in [*PUBLISHED, *PACKAGED] if "/" not in name)]
BUILT = b"Built inside WolfOS by GNU as and ld\n"
RECORD = {"name": "kurt", "count": [1, 2.5, None], "own": {"yes": True}}
# What is run and how it ends.
RUNS = [
    ("linux check", 42),
    ("linux dcheck", 42),
    ("linux into found rg -n wol", 0),
    ("linux rg nothing poem", 1),
    ("linux into names fd check", 0),
    ("linux into made jq . record", 0),
    ("linux family", 43),
    ("linux dfamily", 43),
    ("linux net", 44),
    ("linux dnet", 44),
    ("linux sh shell.sh", 0),
    ("linux sh build.sh", 0),
    ("linux typed", terminal_keys.END),
    ("linux sh", terminal_keys.SHELL_END),
    ("linux window", linux_windows.END),
    ("linux simple-shm", 0),
    ("linux crash", 139),
    ("linux check", 42),
    # As from WolfFiles: its first bytes say what runs it.
    ("open data/linux/bin/check", 42),
    ("linux nobody", 1),
    ("apps/linux.elf", 22),
]
TYPED = {"linux typed": terminal_keys.type_in, "mac typed": terminal_keys.type_in, "linux sh": terminal_keys.type_shell,
         "linux window": linux_windows.use_window, "linux simple-shm": linux_windows.use_published,
         "mac windows": mac_windows.use_window, "mac controlgallery": mac_windows.use_gallery, "mac histogram": mac_windows.use_histogram,
         "mac shared/controlgallery": mac_windows.use_gallery, "mac shared/histogram": mac_windows.use_histogram,
         "open data/mac/hut.app": mac_windows.use_hut, "open data/mac/paper.app": mac_windows.use_paper}
EXIT = re.compile(r"^WOLFOS_APP_EXIT name=(?:linux|mac) pid=(\d+) exit=(-?\d+) .*\bframes_freed=[1-9]\d* pmm_no_leak=(\d)$", re.M)
CHILD = re.compile(r"^WOLFOS_APP_CHILD pid=(\d+) parent=\d+$", re.M)
SPAWN = re.compile(r"^WOLFOS_APP_SPAWN name=\S+ pid=(\d+) ", re.M)


def check(text: str, runs: list[tuple[str, int]]) -> str | None:
    """Why `text` does not show each of `runs` ending as it should."""
    text = text.replace("\r", "")
    exits = {pid: int(code) for pid, code, whole in EXIT.findall(text) if whole == "1"}
    children, started = CHILD.findall(text), SPAWN.findall(text)
    given = [pid for pid in started if pid not in children]
    for pid, (words, code) in zip([*given, *[None] * len(runs)], runs):
        if exits.get(pid) != code:
            return f"{words}: ended with {exits.get(pid)}, not {code}"
    if len(given) != len(runs):
        return f"{len(given)} programs, not {len(runs)}"
    # What they started ended too, and gave everything back.
    if lost := [pid for pid in started if pid not in exits]:
        return f"processes {', '.join(lost)} did not end whole"
    for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
        if bad in text:
            return f"{bad} in the log"
    return None


def stranger() -> bytes:
    """A WolfOS program that asks for a page at 4 MiB and ends with the error.
    Called linux, it still is not the one that may."""
    code = bytes.fromhex(
        "b828000000 bf01000000 be03000000 ba00004000 cd80"  # MEM_MAP(1, read and write, 0x400000)
        "f7d8 89c7 31f6 b809000000 cd80 0f0b"  # EXIT_STATUS(-what it answered)
    )
    place = 0x401000
    head = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\2\1\1", 2, 62, 1, place, 64, 0, 0, 64, 56, 1, 64, 0, 0)
    head += struct.pack("<IIQQQQQQ", 1, 5, 4096, place, place, len(code), len(code), 4096)
    return head.ljust(4096, b"\0") + code


def drive(desktop: Desktop, runs: list[tuple[str, int]], picture: Path, where: str) -> None:
    """Run each at the desktop's terminal and see to it that it ends as it should."""
    try:
        desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        for words, code in runs:
            desktop.deadline = time.monotonic() + 120
            # The next number: those it starts come after it.
            pid = max(map(int, SPAWN.findall(desktop.text().replace("\r", ""))), default=0) + 1
            # Called as its file is.
            opened = words.startswith("open ")
            mark = f"WOLFOS_APP_EXIT name={Path((runs[0][0] if opened else words).split()[0]).stem} pid={pid} "
            if words in TYPED:
                TYPED[words](desktop, words if opened else f"run {words}", Path((runs[0][0] if opened else words).split()[0]).stem)
                continue
            desktop.enter(words if opened else f"run {words}", mark)
            at = desktop.output.index(mark.encode())
            desktop.wait("\r\n", at)
            if f" exit={code} " not in (row := desktop.output[at:].split(b"\r\n")[0].decode()):
                raise ValueError(f"{where}: {words}: want {code}: {row}")
        desktop.deadline = time.monotonic() + 30
        desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
        text = desktop.text()
    except Exception:
        print(desktop.text()[-4000:], file=sys.stderr)
        # What a program said is only on the screen.
        if desktop.proc.poll() is None:
            desktop.qmp.execute("screendump", filename=str(picture.resolve()))
        raise
    finally:
        desktop.stop()
    # First: a program that failed left files out.
    if problem := check(text, runs):
        print(text[-6000:], file=sys.stderr)
        raise ValueError(f"{where}: {problem}")


def run(iso: Path, programs: Path, cpus: int) -> str:
    with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(64 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        for folder in ("apps", "data", "data/linux", *(f"data/linux/{name}" for name in ("bin", "lib", "lib64", "home", "tmp", "lib/x86_64-linux-gnu", "build", "build/out"))):
            volume.mkdir(folder)
        volume.put("apps/linux.elf", stranger())
        for name in PROGRAMS:
            volume.put(f"data/linux/bin/{name}", (programs / name).read_bytes())
        for library in sorted((programs / "lib").iterdir()):
            place = LOADER.strip("/") if library.name == Path(LOADER).name else f"lib/x86_64-linux-gnu/{library.name}"
            volume.put(f"data/linux/{place}", library.read_bytes())
        volume.put("data/linux/poem", POEM.encode())
        for path in (SOURCE / "shell.sh", SOURCE / "build.sh"):
            volume.put(f"data/linux/{path.name}", path.read_bytes())
        for path in sorted((SOURCE / "build").iterdir()):
            volume.put(f"data/linux/build/{path.name}", path.read_bytes())
        volume.put("data/linux/record", json.dumps(RECORD).encode())
        # QEMU takes the last count it is given.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus)])
        drive(desktop, RUNS, iso.with_suffix(f".linux-{cpus}.failed.ppm"), f"{cpus} processors")
        found, names, made, shell, by_make, by_ninja = (
            volume.get(f"data/linux/{name}").decode() for name in ("found", "names", "made", "shell.said", "build/make.said", "build/ninja.said")
        )
        said = volume.get("data/linux/said").decode()
        built = [volume.get(f"data/linux/build/{name}") for name in ("made", "out/said")]
    if found != "poem:1:one wolf\npoem:3:three wolves\n":
        raise ValueError(f"{cpus} processors: ripgrep found {found!r}")
    if sorted(names.split()) != ["bin/check", "bin/dcheck"]:
        raise ValueError(f"{cpus} processors: fd found {names!r}")
    if made != json.dumps(RECORD, indent=2) + "\n":
        raise ValueError(f"{cpus} processors: jq wrote {made!r}")
    if shell != (expected := (programs / "shell.said").read_text()):
        raise ValueError(f"{cpus} processors: the shell said {shell!r}, and on Linux {expected!r}")
    if said != terminal_keys.SHELL_SAID:
        raise ValueError(f"{cpus} processors: what was typed at the shell gave {said!r}")
    if built != [BUILT] * 2:
        raise ValueError(f"{cpus} processors: what was built says {built}")
    # Once each, though asked twice.
    if by_make.count("ld -o hello") != 1 or by_ninja.count("ld -o out/hello") != 1 or "no work to do" not in by_ninja:
        raise ValueError(f"{cpus} processors: make said {by_make!r} and Ninja {by_ninja!r}")
    return f"PASS: {cpus} processors: Linux programs run, start others and build one, with the C library in them and beside them, and end alone"


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO PROGRAMS", file=sys.stderr)
        return 2
    try:
        with ThreadPoolExecutor(2) as pool:
            for line in pool.map(lambda cpus: run(Path(sys.argv[1]), Path(sys.argv[2]), cpus), (1, 2)):
                print(line, flush=True)
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
