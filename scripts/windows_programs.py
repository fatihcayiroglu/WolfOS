#!/usr/bin/env python3
"""Put the Windows programs WolfBridge is tested with into a folder (ADR-0515).

`check.exe`, its libraries, `net.exe` and `gui.exe` are built here, from tests/windows,
by Rust and its own linker: nothing of Windows is needed. Ninja, YASM
and Notepad2 are the files their projects published, taken only if every byte is as it was when
they were first looked at. They only ever run inside WolfOS.
"""
from __future__ import annotations

import hashlib
import io
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile

ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
# Name, where from, SHA-256 of what is there, and the file in the archive.
PUBLISHED = [
    ("ninja.exe", "https://github.com/ninja-build/ninja/releases/download/v1.12.1/ninja-win.zip",
     "f550fec705b6d6ff58f2db3c374c2277a37691678d6aba463adcbb129108467a", "ninja.exe"),
    ("yasm.exe", "https://github.com/yasm/yasm/releases/download/v1.3.0/yasm-1.3.0-win64.exe",
     "d160b1d97266f3f28a71b4420a0ad2cd088a7977c2dd3b25af155652d8d8d91f", None),
    ("notepad2.exe", "https://github.com/XhmikosR/notepad2-mod/releases/download/4.2.25.998/Notepad2-mod.4.2.25.998_x64.zip",
     "c893ce4ac5f38ae9500d92f3ff4060542da2eae93a7d602b4bb5c4bec7562516", "Notepad2.exe"),
]


def checked(content: bytes, sha256: str, inside: str | None) -> bytes:
    """The program in what was fetched, which has to be what is expected."""
    found = hashlib.sha256(content).hexdigest()
    if found != sha256:
        raise ValueError(f"not the published file: SHA-256 {found}, not {sha256}")
    if inside is None:
        return content
    with zipfile.ZipFile(io.BytesIO(content)) as archive:
        return archive.read(inside)


def fetch(url: str) -> bytes:
    command = ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "4", "--max-time", "120", url]
    return subprocess.run(command, check=True, capture_output=True).stdout


def build(out: Path) -> None:
    sysroot, version = (
        subprocess.run(["rustc", *words], check=True, capture_output=True, text=True).stdout
        for words in (["--print", "sysroot"], ["-vV"])
    )
    host = next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))
    linker = Path(sysroot.strip()) / "lib/rustlib" / host / "bin/rust-lld"
    source = ROOT / "tests/windows/check"

    def compile_(name: str, *words: str, source: Path = source) -> None:
        subprocess.run([
            "rustc", "--edition=2024", "-D", "warnings", "-O", "-C", "panic=abort", "-C", "strip=symbols", "--target", TARGET,
            "-C", f"linker={linker}", "-C", "linker-flavor=lld-link", "-C", "link-arg=/nodefaultlib",
            *words, "-o", str(out / name), str(source / f"{Path(name).stem}.rs"),
        ], check=True)

    compile_("part.dll", "--crate-type=cdylib", "-C", "link-arg=/entry:DllMain", "-C", f"link-arg=/def:{source / 'part.def'}")
    # The same library by another name, for loading it later.
    shutil.copyfile(out / "part.dll", out / "more.dll")
    compile_("check.exe", "--crate-type=bin", "-C", "link-arg=/entry:mainCRTStartup", "-C", "link-arg=/subsystem:console")
    compile_("net.exe", "--crate-type=bin", "-C", "link-arg=/entry:mainCRTStartup", "-C", "link-arg=/subsystem:console",
             source=ROOT / "tests/windows/net")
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
    out.mkdir(parents=True, exist_ok=True)
    try:
        build(out)
        for name, url, sha256, inside in PUBLISHED:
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
