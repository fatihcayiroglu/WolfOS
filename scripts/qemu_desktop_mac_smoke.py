#!/usr/bin/env python3
"""Programs for macOS run on the desktop (WolfDarwin, ADR-0544).

`check` looks whether text, files, time, threads, signals and other processes are
as macOS has them; it is there with both ways to say what has to be put right in
a program when it starts. `throws` throws in C++, `objects` is in
Objective-C with Foundation, built twice (ADR-0560), and `kit` is a program in Rust with
Rust's own library, whose panics are caught. `net` tries sockets and `kqueue` within
the machine. `queues`, `reads` and `own` try what Swift's library asks for (ADR-0584).
ripgrep and fd search the disk, jq and SwiftFormat reformat files, SwiftLint lists its rules and Ninja
builds what is not up to date, as they were published for macOS. Keys are typed for `typed`. `windows` and two examples of libui, as they were
published, are used in their windows (ADR-0560), also with libui as a library beside them;
`brought.app` has libraries, a framework and a bundle of its own (ADR-0580), and the windows and menus of
`hut.app` are in nib files (ADR-0581). `paper.app` opens and saves files as documents do (ADR-0582). A program that breaks
its memory ends alone, and `linux` does not take one for its own. On one processor and on two.

The processor has what every Intel Mac's has: the published programs use it
without asking.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import sys
import tempfile

from linux_programs import POEM
from mac_programs import PUBLISHED, SOURCE, WINDOWS
import mac_windows
from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_linux_smoke import RECORD, drive
import terminal_keys
from wolffs_image import Volume

PROCESSOR = "qemu64,+rdrand,+rdseed,+ssse3,+sse4.1,+sse4.2,+popcnt,enforce"
HOWL = """class Wolf{
var name:String
    init( name:String ){ self.name=name ;}
  func howl(times:Int)->String {
      if( times>2 ){ return (self.name+"!") }
      else { return "é 🐺 \\(name)" }
    }
}
"""
IN_ORDER = """class Wolf {
    var name: String
    init(name: String) { self.name = name }
    func howl(times: Int) -> String {
        if times > 2 { return (name + "!") }
        else { return "é 🐺 \\(name)" }
    }
}
"""
# What the name of a link ends with on the disk.
LINK = ".@link"
PROGRAMS = ["check", "chained", "throws", "threw", "objects", "counted", "kit", "net", "typed", "old", "tasks", "queues", "reads", "own", "into", "crash", "sh", "windows", *WINDOWS, *(name for name, *_ in PUBLISHED)]
# What is run and how it ends.
RUNS = [
    ("mac check", 47),
    ("mac chained", 47),
    ("mac throws", 48),
    ("mac threw", 48),
    ("mac objects", 51),
    ("mac counted", 51),
    ("mac kit", 49),
    ("mac net", 50),
    ("mac into found rg -n wolves", 0),
    ("mac rg nothing poem", 1),
    ("mac into names fd check", 0),
    ("mac into made jq . record", 0),
    ("mac into first ninja", 0),
    ("mac into second ninja", 0),
    # Another `more`, on which only the last file depends.
    ("mac into more ninja --version", 0),
    ("mac into third ninja", 0),
    ("mac into failed ninja out/never", 1),
    # It begins as programs before macOS 10.8 do.
    ("mac old gray wolf", 57),
    # It starts itself, talks with it and ends it.
    ("mac tasks", 58),
    ("mac queues", 61),
    ("mac reads", 62),
    ("mac own", 63),
    # In Swift: a file is put in order, and the rules of the other are listed.
    ("mac swiftformat howl.swift", 0),
    ("mac into rules swiftlint rules", 0),
    ("mac typed", terminal_keys.END),
    ("mac windows", mac_windows.END),
    ("mac controlgallery", 0),
    ("mac histogram", 0),
    # With what they bring along: an application's folder, and libui as a library.
    ("open data/mac/brought.app", 54),
    ("open data/mac/hut.app", mac_windows.HUT_END),
    ("open data/mac/paper.app", mac_windows.PAPER_END),
    ("mac shared/controlgallery", 0),
    ("mac shared/histogram", 0),
    ("mac crash", 139),
    ("mac check", 47),
    ("open data/mac/bin/check", 47),
    ("mac nobody", 1),
    ("linux check", 126),
]


def run(iso: Path, programs: Path, cpus: int) -> str:
    where = f"{cpus} processors"
    with tempfile.TemporaryDirectory(prefix="wolfos-mac-") as tmp:
        image = Path(tmp) / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(128 << 20)
        volume = Volume(image, Path(tmp))
        volume.format()
        # Their own colours (ADR-0629): scripts/qemu_desktop_look_smoke.py has the others.
        volume.put("settings.conf", b"programs=own\n")
        for folder in ("data", "data/linux", "data/mac", *(f"data/mac/{name}" for name in ("bin", "home", "tmp"))):
            volume.mkdir(folder)
        for name in PROGRAMS:
            volume.put(f"data/mac/bin/{name}", (programs / name).read_bytes())
        volume.put("data/linux/check", (programs / "check").read_bytes())
        for path in sorted((SOURCE / "build").iterdir()):
            volume.put(f"data/mac/{path.name}", path.read_bytes())
        for folder in ("brought.app", "hut.app", "paper.app", "shared"):
            volume.mkdir(f"data/mac/{folder}")
            for path in sorted((programs / folder).rglob("*")):
                place = f"data/mac/{path.relative_to(programs)}"
                if path.is_symlink():
                    volume.put(place + LINK, os.readlink(path).encode())
                else:
                    volume.mkdir(place) if path.is_dir() else volume.put(place, path.read_bytes())
        # What a panel for files shows.
        volume.mkdir("data/mac/home/Docs")
        volume.put("data/mac/home/wolf.txt", b"wolf\n")
        volume.put("data/mac/poem", POEM.encode())
        volume.put("data/mac/howl.swift", HOWL.encode())
        volume.put("data/mac/record", json.dumps(RECORD).encode())
        # QEMU takes the last count and processor it is given.
        desktop = Desktop(iso, Path(tmp), [*UNIT_DEVICE, *nvme(image), "-smp", str(cpus), "-cpu", PROCESSOR])
        drive(desktop, RUNS, iso.with_suffix(f".mac-{cpus}.failed.ppm"), where)
        found, names, made = (volume.get(f"data/mac/{name}").decode() for name in ("found", "names", "made"))
        howl, rules = (volume.get(f"data/mac/{name}").decode() for name in ("howl.swift", "rules"))
        first, second, third, failed, built = (
            volume.get(f"data/mac/{name}").decode() for name in ("first", "second", "third", "failed", "out/all")
        )
    if found != "poem:3:three wolves\n":
        raise ValueError(f"{where}: ripgrep found {found!r}")
    if howl != IN_ORDER:
        raise ValueError(f"{where}: SwiftFormat wrote {howl!r}")
    if rules.count("\n|") < 90 or "| yoda_condition " not in rules:
        raise ValueError(f"{where}: SwiftLint listed {rules!r}")
    if names != "bin/check\n":
        raise ValueError(f"{where}: fd found {names!r}")
    if made != json.dumps(RECORD, indent=2) + "\n":
        raise ValueError(f"{where}: jq wrote {made!r}")
    if sorted(line.split("] ")[1] for line in first.splitlines()) != [f"join out/{name}" for name in ("all", "one", "three", "two")]:
        raise ValueError(f"{where}: Ninja said {first!r}")
    if "no work to do" not in second or third != "[1/1] join out/all\n" or "ninja: build stopped" not in failed:
        raise ValueError(f"{where}: Ninja said {second!r}, {third!r} and {failed!r}")
    if built != "wolf\nwolf\nfox\nfox\n1.12.1\n":
        raise ValueError(f"{where}: Ninja built {built!r}")
    return f"PASS: {where}: programs for macOS run, start others and end alone; an application brings its own libraries, another its windows in files; ripgrep, fd, jq, Ninja, SwiftFormat, SwiftLint and libui's windows as they were published"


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
