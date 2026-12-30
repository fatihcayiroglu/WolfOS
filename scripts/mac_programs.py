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
looked at. So are two of libui's examples, which have windows.
They only ever run inside WolfOS.
"""
from __future__ import annotations

from pathlib import Path
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile

from linux_programs import inside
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
]
# Those with windows: libui's own examples, with libui in them.
LIBUI = ("https://github.com/andlabs/libui/releases/download/alpha4.1/examples-alpha4.1-darwin-amd64-static.tgz",
         "3461d0bb560b89f9b88d3b0cbce2bd443f3fc36f9d1bdc1e465ad0395b175a3e")
WINDOWS = ["controlgallery", "histogram"]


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
        build(out, "windows", "windows.m", "10.15")
        build_kit(out)
        url, sha256 = LIBUI
        examples = checked(fetch(url), sha256, None)
        for name in WINDOWS:
            (out / name).write_bytes(inside(examples, f"./{name}"))
        for name, url, sha256, part in PUBLISHED:
            (out / name).write_bytes(inside(checked(fetch(url), sha256, None), part))
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print(f"Programs for macOS in {out}: {', '.join(sorted(p.name for p in out.iterdir()))}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
