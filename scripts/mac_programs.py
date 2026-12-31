#!/usr/bin/env python3
"""Put the programs for macOS that WolfDarwin is tested with into a folder
(ADR-0544).

`check`, `into`, `crash`, `net`, `sh` and, in C++, `throws` are built here from
tests/mac by clang and LLVM's linker, with a header of our own: there is nothing of Apple's in
them. `check` and `throws` are there twice, with what is to be put right when they
start said in the older way and in the newer. `objects`, in Objective-C with a
header of our own too, keeps count of who holds what itself, `counted` is the same
with the compiler doing it. `bundle` is an application's, with a folder of its own
(ADR-0569). `windows` has a window. `kit` is in Rust, with Rust's own
library for macOS. ripgrep, fd, jq and Ninja are the files their projects
published for macOS, taken only if every byte is as it was when they were first
looked at. So are two of libui's examples, which have windows, once
with libui in them and once beside it in `shared` (ADR-0580).
They only ever run inside WolfOS.
"""
from __future__ import annotations

from collections.abc import Callable
from pathlib import Path
import os
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile

from linux_programs import inside
import mac_nibs
from windows_programs import checked, fetch

SOURCE = Path(__file__).resolve().parent.parent / "tests/mac"
# Name, where from, SHA-256 of what is there, and the file in the archive.
PUBLISHED = [
    ("rg", "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-apple-darwin.tar.gz",
     "fc87e78f7cb3fea12d69072e7ef3b21509754717b746368fd40d88963630e2b3", "ripgrep-14.1.1-x86_64-apple-darwin/rg"),
    ("fd", "https://github.com/sharkdp/fd/releases/download/v10.2.0/fd-v10.2.0-x86_64-apple-darwin.tar.gz",
     "991a648a58870230af9547c1ae33e72cb5c5199a622fe5e540e162d6dba82d48", "fd-v10.2.0-x86_64-apple-darwin/fd"),
    ("jq", "https://github.com/jqlang/jq/releases/download/jq-1.7.1/jq-macos-amd64",
     "4155822bbf5ea90f5c79cf254665975eb4274d426d0709770c21774de5407443", None),
    ("ninja", "https://github.com/ninja-build/ninja/releases/download/v1.12.1/ninja-mac.zip",
     "89a287444b5b3e98f88a945afa50ce937b8ffd1dcc59c555ad9b1baf855298c9", "ninja"),
    # Two in Swift, which have the whole of Swift's library in them (ADR-0584).
    ("swiftformat", "https://raw.githubusercontent.com/nicklockwood/SwiftFormat/0.35.0/CommandLineTool/swiftformat",
     "4687f865503bc1e9ed9b3612f776c9e64c55e81bbde06690dce69afbb507582e", None),
    ("swiftlint", "https://github.com/realm/SwiftLint/releases/download/0.25.0/portable_swiftlint.zip",
     "2bec6421b336fbb22308ee48e21eedb785167a64632f977b2fff556ba82b82b3", "swiftlint"),
]
# Those with windows: libui's own examples, with libui in them.
LIBUI = ("https://github.com/andlabs/libui/releases/download/alpha4.1/examples-alpha4.1-darwin-amd64-static.tgz",
         "3461d0bb560b89f9b88d3b0cbce2bd443f3fc36f9d1bdc1e465ad0395b175a3e")
WINDOWS = ["controlgallery", "histogram"]
# The same with libui beside them, as a library.
SHARED = [
    ("https://github.com/andlabs/libui/releases/download/alpha4.1/examples-alpha4.1-darwin-amd64-shared.tgz",
     "3864f9a795c9108ea2937cf85815e5be93b1a7737079360d4bbf89e75cb80c20", [f"./{name}" for name in WINDOWS]),
    ("https://github.com/andlabs/libui/releases/download/alpha4.1/libui-alpha4.1-darwin-amd64-shared.tgz",
     "40c944b68cf3ab7b04d569663df3051f964b8d2bea5114aa9415015dc383b0d8", ["libui.A.dylib"]),
]


def tool(name: str) -> str:
    """LLVM's tools are also called by their version."""
    for known in (name, *(f"{name}-{version}" for version in range(21, 14, -1))):
        if found := shutil.which(known):
            return found
    raise ValueError(f"{name} is not on this machine")


def build(out: Path, name: str, source: str, system: str, *words: str, kind: list[str] = []) -> None:
    thing = out / f"{name}.o"
    own = {".cc": ["-std=c++17", "-nostdinc++"], ".m": ["-fobjc-exceptions", "-fobjc-weak", "-fblocks"]}.get(Path(source).suffix, [])
    subprocess.run([tool("clang"), "-target", f"x86_64-apple-macos{system}", *own, *kind, "-O1", "-Wall", "-Wextra", "-Werror", "-nostdinc", "-fno-builtin",
                    "-c", str(SOURCE / source), "-o", str(thing)], check=True)
    subprocess.run([tool("ld64.lld"), "-arch", "x86_64", "-platform_version", "macos", system, system, "-undefined", "dynamic_lookup", *words,
                    "-o", str(out / name), str(thing), str(SOURCE / "libSystem.tbd")], check=True)
    thing.unlink()


def build_old(out: Path) -> None:
    """A program that starts itself, as before macOS 10.8 (ADR-0582): `lld` writes no such one any more."""
    build(out, "old", "old.c", "10.15", "-e", "start", "-headerpad", "0x200")
    file = bytearray((out / "old").read_bytes())
    count, size = struct.unpack_from("<II", file, 16)
    at, end = 32, 32 + size
    if any(file[end:end + 184]):
        raise ValueError("there is no room behind the commands of the old program")
    for _ in range(count):
        command, length = struct.unpack_from("<II", file, at)
        if command == 0x19 and file[at + 8:at + 24].rstrip(b"\0") == b"__TEXT":
            base, = struct.unpack_from("<Q", file, at + 24)
        elif command == 0x80000028:
            main, (entry,) = at, struct.unpack_from("<Q", file, at + 8)
        at += length
    registers = bytearray(struct.pack("<IIII", 5, 184, 4, 42).ljust(184, b"\0"))
    struct.pack_into("<Q", registers, 144, base + entry)
    # It takes the place of the 24 bytes that said where `main` is.
    file[main:end + 160] = file[main + 24:end] + registers
    struct.pack_into("<I", file, 20, size + 160)
    (out / "old").write_bytes(file)


def build_brought(out: Path) -> None:
    """An application with two libraries, a framework and a bundle of its own (ADR-0580)."""
    contents = out / "brought.app/Contents"
    frameworks, fang, plug = contents / "Frameworks", contents / "Frameworks/Fang.framework", contents / "PlugIns/Plug.bundle/Contents"
    shutil.rmtree(contents.parent, ignore_errors=True)
    for folder in (contents / "MacOS", fang / "Versions/A/Resources", plug / "MacOS"):
        folder.mkdir(parents=True)
    # As Apple's tools lay a framework out: each version, and links to the one that is used.
    for link, to in (("Versions/Current", "A"), ("Fang", "Versions/Current/Fang"), ("Resources", "Versions/Current/Resources")):
        (fang / link).symlink_to(to)

    def part(place: Path, source: str, *words: str, name: str | None = None, chained: bool = False) -> None:
        named = ["-dylib", "-install_name", name] if name else []
        build(place.parent, place.name, f"brought/{source}", "11.0", *named, *words, *(["-fixup_chains"] if chained else []))

    howl, pack = frameworks / "libhowl.dylib", frameworks / "libpack.dylib"
    part(howl, "howl.c", name="@loader_path/libhowl.dylib")
    part(pack, "pack.c", "-reexport_library", str(howl), name="@rpath/libpack.dylib")
    framework = fang / "Versions/A/Fang"
    part(framework, "fang.m", str(pack), "-rpath", "@loader_path/../../..", name="@rpath/Fang.framework/Versions/A/Fang", chained=True)
    part(plug / "MacOS/Plug", "plug.m", "-bundle", str(framework), chained=True)
    # One that will not be there.
    with tempfile.TemporaryDirectory(prefix="wolfos-mac-") as elsewhere:
        nobody = Path(elsewhere) / "libnobody.dylib"
        (Path(elsewhere) / "nobody.c").write_text("int nobody(void) { return 0; }\n")
        build(nobody.parent, nobody.name, str(nobody.parent / "nobody.c"), "11.0", "-dylib", "-install_name", "@rpath/libnobody.dylib")
        part(contents / "MacOS/brought", "brought.m", str(framework), str(pack), "-weak_library", str(nobody), "-rpath", "@executable_path/../Frameworks")
    for place, program, name in ((contents, "brought", "org.wolfos.brought"), (fang / "Versions/A/Resources", "Fang", "org.wolfos.fang"), (plug, "Plug", "org.wolfos.plug")):
        (place / "Info.plist").write_text('<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict>'
                                          f"<key>CFBundleExecutable</key><string>{program}</string><key>CFBundleIdentifier</key><string>{name}</string></dict></plist>\n")
    (fang / "Versions/A/Resources/fang.txt").write_text("sharp\n")


def build_app(out: Path, name: str, nibs: dict[str, Callable[[], bytes]], more: str = "") -> None:
    """An application whose windows are in nib files (ADR-0581)."""
    contents = out / f"{name}.app/Contents"
    shutil.rmtree(contents.parent, ignore_errors=True)
    for folder in ("MacOS", "Resources/Base.lproj"):
        (contents / folder).mkdir(parents=True)
    build(contents / "MacOS", name, f"{name}/{name}.m", "10.15")
    mac_nibs.write(contents / "Resources/Base.lproj", nibs)
    (contents / "Info.plist").write_text('<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict>'
                                         f"<key>CFBundleExecutable</key><string>{name}</string><key>CFBundleIdentifier</key><string>org.wolfos.{name}</string>"
                                         f"<key>NSMainNibFile</key><string>MainMenu</string><key>NSPrincipalClass</key><string>NSApplication</string>{more}</dict></plist>\n")


def build_hut(out: Path) -> None:
    build_app(out, "hut", mac_nibs.HUT)


def build_paper(out: Path) -> None:
    """One whose windows are of files, which it opens and saves (ADR-0582)."""
    def kind(shown: str, name: str) -> str:
        return (f"<dict><key>CFBundleTypeName</key><string>{shown}</string><key>CFBundleTypeRole</key><string>Editor</string><key>NSDocumentClass</key><string>Paper</string>"
                f"<key>LSItemContentTypes</key><array><string>{name}</string></array></dict>")
    build_app(out, "paper", mac_nibs.PAPER,
              f"<key>CFBundleDocumentTypes</key><array>{kind('Wolf Paper', 'org.wolfos.paper')}{kind('Plain Text', 'public.plain-text')}</array>"
              "<key>UTExportedTypeDeclarations</key><array><dict><key>UTTypeIdentifier</key><string>org.wolfos.paper</string>"
              "<key>UTTypeTagSpecification</key><dict><key>public.filename-extension</key><array><string>paper</string></array></dict></dict></array>")


def build_kit(out: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-mac-") as libraries:
        # Rust asks for these three by name; they are all one.
        for name in ("System", "c", "m"):
            shutil.copyfile(SOURCE / "libSystem.tbd", Path(libraries) / f"lib{name}.tbd")
        # Without an SDK of Apple's it would warn that there is none.
        around = {**os.environ, "SDKROOT": libraries, "MACOSX_DEPLOYMENT_TARGET": "10.15"}
        subprocess.run(["rustc", "--edition=2024", "-D", "warnings", "-O", "-C", "strip=symbols", "--target", "x86_64-apple-darwin",
                        "-C", f"linker={tool('ld64.lld')}", "-C", "linker-flavor=ld64.lld", "-C", f"link-arg=-L{libraries}",
                        "-C", "link-arg=-undefined", "-C", "link-arg=dynamic_lookup", "-o", str(out / "kit"), str(SOURCE / "kit.rs")],
                       check=True, env=around)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    try:
        for name in ("check", "into", "crash", "net", "sh"):
            build(out, name, f"{name}.c", "10.15")
        build(out, "typed", "../linux/typed.c", "10.15")
        build(out, "chained", "check.c", "11.0", "-fixup_chains")
        build(out, "throws", "throws.cc", "10.15")
        build(out, "threw", "throws.cc", "11.0", "-fixup_chains")
        build(out, "objects", "objects.m", "10.15")
        build(out, "counted", "objects.m", "11.0", "-fixup_chains", kind=["-fobjc-arc", "-fobjc-arc-exceptions", "-Wno-arc-performSelector-leaks"])
        build(out, "bundle", "bundle.m", "10.15")
        build(out, "tasks", "tasks.m", "10.15")
        build(out, "queues", "queues.m", "10.15")
        build(out, "reads", "reads.m", "10.15")
        build(out, "own", "own.m", "10.15")
        build(out, "windows", "windows.m", "10.15")
        build(out, "drags", "drags.m", "10.15")
        build_old(out)
        build_brought(out)
        build_hut(out)
        build_paper(out)
        build_kit(out)
        url, sha256 = LIBUI
        examples = checked(fetch(url), sha256, None)
        for name in WINDOWS:
            (out / name).write_bytes(inside(examples, f"./{name}"))
        (out / "shared").mkdir(exist_ok=True)
        for url, sha256, names in SHARED:
            archive = checked(fetch(url), sha256, None)
            for name in names:
                (out / "shared" / Path(name).name).write_bytes(inside(archive, name))
        for name, url, sha256, part in PUBLISHED:
            (out / name).write_bytes(inside(checked(fetch(url), sha256, None), part))
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print(f"Programs for macOS in {out}: {', '.join(sorted(p.name for p in out.iterdir()))}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
