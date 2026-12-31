#!/usr/bin/env python3
"""Put the Windows programs WolfBridge is tested with into a folder (ADR-0515).

`check.exe`, its libraries, `net.exe`, `office.exe`, `play.exe`, `plus.exe`, `real.exe`, `sound.exe`, `solid.exe`, `typed.exe`, `voice.exe`
and `gui.exe` are built here,
from tests/windows, by Rust and its own linker, and `throw.exe` by Clang: nothing of
Windows is needed. Ninja, YASM, Notepad2, 7-Zip and SDL2 are the files their projects
published, taken only if every byte is as it was when they were first looked at.
The same but Ninja, for 32-bit Windows (ADR-0545), are in the folder `x86`.
They only ever run inside WolfOS.
"""
from __future__ import annotations

import hashlib
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parent.parent
TARGETS = {"": "x86_64-pc-windows-msvc", "x86": "i686-pc-windows-msvc"}
SEVEN_ZIP = ("https://github.com/ip7z/7zip/releases/download/24.09/7z2409-extra.7z", "43ae97658d0fc5b4eec4d409d85f7bed74a80945fd5704333a3599e0bd79b5fc")
# Name, where from, SHA-256 of what is there, and the file in the archive.
PUBLISHED = [
    ("ninja.exe", "https://github.com/ninja-build/ninja/releases/download/v1.12.1/ninja-win.zip",
     "f550fec705b6d6ff58f2db3c374c2277a37691678d6aba463adcbb129108467a", "ninja.exe"),
    ("yasm.exe", "https://github.com/yasm/yasm/releases/download/v1.3.0/yasm-1.3.0-win64.exe",
     "d160b1d97266f3f28a71b4420a0ad2cd088a7977c2dd3b25af155652d8d8d91f", None),
    ("notepad2.exe", "https://github.com/XhmikosR/notepad2-mod/releases/download/4.2.25.998/Notepad2-mod.4.2.25.998_x64.zip",
     "c893ce4ac5f38ae9500d92f3ff4060542da2eae93a7d602b4bb5c4bec7562516", "Notepad2.exe"),
    ("7za.exe", *SEVEN_ZIP, "x64/7za.exe"),
    ("SDL2.dll", "https://github.com/libsdl-org/SDL/releases/download/release-2.30.11/SDL2-2.30.11-win32-x64.zip",
     "865fbaf672d864b86351715603140a0166fb358c30ccb7f8b0b32a65bf1c8659", "SDL2.dll"),
    ("x86/yasm.exe", "https://github.com/yasm/yasm/releases/download/v1.3.0/yasm-1.3.0-win32.exe",
     "db8ef9348ae858354cee4cc2f99e0f36de8a47a121de4cfeea5a16d45dd5ac1b", None),
    ("x86/notepad2.exe", "https://github.com/XhmikosR/notepad2-mod/releases/download/4.2.25.998/Notepad2-mod.4.2.25.998_x86.zip",
     "ea049cbfdf502a10507f95e438853086f714237ceaaf1171c44a409cb40b7001", "Notepad2.exe"),
    ("x86/7za.exe", *SEVEN_ZIP, "7za.exe"),
    ("x86/SDL2.dll", "https://github.com/libsdl-org/SDL/releases/download/release-2.30.11/SDL2-2.30.11-win32-x86.zip",
     "216b2dc1921bbf1e23a4e5d5d89b9c8b9e34ceb5673de7d6d9199b5f20d793dc", "SDL2.dll"),
]
# What the programs get from libraries without Rust's own way to say so: the C++
# program all of it, those for x86 what the compiler calls and what its handlers
# are.
# How many bytes of arguments, where a function for x86 takes them off the stack.
TAKEN = {"CreateThread": 24, "ExitProcess": 4, "GetStdHandle": 4, "RaiseException": 16, "WaitForSingleObject": 8, "WriteFile": 20, "_CxxThrowException": 8}
RUNTIME = ["_CxxThrowException", "__CxxFrameHandler3", "__RTCastToVoid", "__RTDynamicCast", "__std_terminate", "__uncaught_exceptions", "_purecall"]
MEMORY = ["memcpy", "memmove", "memset", "memcmp", "strlen"]
LONG = ["_alldiv", "_alldvrm", "_allmul", "_allrem", "_allshl", "_allshr", "_aulldiv", "_aulldvrm", "_aullrem", "_aullshr"]


def checked(content: bytes, sha256: str, inside: str | None) -> bytes:
    """The program in what was fetched, which has to be what is expected."""
    found = hashlib.sha256(content).hexdigest()
    if found != sha256:
        raise ValueError(f"not the published file: SHA-256 {found}, not {sha256}")
    if inside is None:
        return content
    if not zipfile.is_zipfile(io.BytesIO(content)):
        with tempfile.NamedTemporaryFile(suffix=".7z") as archive:
            archive.write(content)
            archive.flush()
            return subprocess.run(["7z", "e", "-so", archive.name, inside], check=True, capture_output=True).stdout
    with zipfile.ZipFile(io.BytesIO(content)) as archive:
        return archive.read(inside)


def fetch(url: str) -> bytes:
    command = ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "4", "--max-time", "120", url]
    return subprocess.run(command, check=True, capture_output=True).stdout


def build(out: Path, target: str) -> None:
    """Our own programs, for one of the two widths."""
    out.mkdir(parents=True, exist_ok=True)
    short = target.startswith("i686")
    sysroot, version = (
        subprocess.run(["rustc", *words], check=True, capture_output=True, text=True).stdout
        for words in (["--print", "sysroot"], ["-vV"])
    )
    host = next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))
    linker = Path(sysroot.strip()) / "lib/rustlib" / host / "bin/rust-lld"
    source = ROOT / "tests/windows/check"
    with tempfile.TemporaryDirectory() as tmp:
        build_in(Path(tmp), out, target, short, linker, source)


def build_in(tmp: Path, out: Path, target: str, short: bool, linker: Path, source: Path) -> None:
    def link(*words: str) -> None:
        subprocess.run([linker, "-flavor", "link", *words], check=True)

    def library(name: str, functions: list[str]) -> str:
        """What a linker has to know of a library: its functions' names."""
        about, made = tmp / f"{name}.def", tmp / f"{name}.lib"
        if short:
            functions = [f"_{function}@{TAKEN[function]} == {function}" if function in TAKEN else function for function in functions]
        about.write_text("\n".join([f"LIBRARY {name}.dll", "EXPORTS", *functions, ""]))
        link("/lib", f"/machine:{'x86' if short else 'x64'}", f"/def:{about}", f"/out:{made}")
        return str(made)

    more = ["/safeseh:no", library("msvcrt", [*MEMORY, "_except_handler3"]), library("ntdll", LONG), library("vcruntime140", RUNTIME)] if short else []

    def compile_(name: str, *words: str, source: Path = source) -> None:
        subprocess.run([
            "rustc", "--edition=2024", "-D", "warnings", "-O", "-C", "panic=abort", "-C", "strip=symbols", "--target", target,
            "-C", f"linker={linker}", "-C", "linker-flavor=lld-link", "-C", "link-arg=/nodefaultlib",
            *(word for name in more for word in ("-C", f"link-arg={name}")), *words, "-o", str(out / name), str(source / f"{Path(name).stem}.rs"),
        ], check=True)

    # A function's name for x86 has how many bytes its arguments are, which nobody
    # outside is to see.
    exports = (source / "part.def").read_text()
    if short:
        exports = exports.replace("part_double @7", "part_double = _part_double@4 @7")
    (tmp / "part.def").write_text(exports)
    compile_("part.dll", "--crate-type=cdylib", "-C", "link-arg=/entry:DllMain", "-C", f"link-arg=/def:{tmp / 'part.def'}")
    # The same library by another name, for loading it later.
    shutil.copyfile(out / "part.dll", out / "more.dll")
    compile_("check.exe", "--crate-type=bin", "-C", "link-arg=/entry:mainCRTStartup", "-C", "link-arg=/subsystem:console")
    for name in ("drags", "net", "office", "play", "plus", "prints", "real", "solid", "sound", "typed", "voice"):
        compile_(f"{name}.exe", "--crate-type=bin", "-C", "link-arg=/entry:mainCRTStartup", "-C", "link-arg=/subsystem:console",
                 source=ROOT / "tests/windows" / name)
    # C++, with the runner's Clang; it needs to know what the libraries have.
    clang = shutil.which("clang") or "clang"
    machine = [] if short else ["__C_specific_handler"]
    libraries = [library("kernel32", [name for name in TAKEN if name[0] != "_"]), library("vcruntime140", [*RUNTIME, *MEMORY, *machine])]
    subprocess.run([clang, f"--target={target}", "-std=c++20", "-O1", "-fexceptions", "-fcxx-exceptions", "-fms-extensions", "-Wall", "-Werror",
                    "-c", str(ROOT / "tests/windows/throw/throw.cpp"), "-o", f"{tmp}/throw.obj"], check=True)
    link("/nodefaultlib", "/entry:mainCRTStartup", "/subsystem:console", f"{tmp}/throw.obj", *more, *libraries, f"/out:{out / 'throw.exe'}")
    windows = ROOT / "tests/windows/gui"
    resources = out / "gui.res"
    subprocess.run([sys.executable, str(windows / "resources.py"), str(resources)], check=True)
    compile_("gui.exe", "--crate-type=bin", "-C", "link-arg=/entry:WinMainCRTStartup", "-C", "link-arg=/subsystem:windows",
             "-C", f"link-arg={resources}", source=windows)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    try:
        for folder, target in TARGETS.items():
            build(out / folder, target)
        for name, url, sha256, inside in PUBLISHED:
            # One archive has a program for each width.
            kept = out / f"{name}.published"
            content = kept.read_bytes() if kept.exists() else fetch(url)
            (out / name).write_bytes(checked(content, sha256, inside))
            kept.write_bytes(content)
    except subprocess.CalledProcessError as error:
        print(f"FAIL: {error}\n{(error.stderr or b'')[-2000:]!r}", file=sys.stderr)
        return 1
    except (OSError, ValueError, KeyError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
