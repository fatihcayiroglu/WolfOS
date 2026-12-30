#!/usr/bin/env python3
"""Put the programs for macOS that WolfDarwin is tested with into a folder
(ADR-0544).

`check`, `into` and `crash` are built here from tests/mac by clang and LLVM's
linker, with a header of our own: there is nothing of Apple's in them. `check` is
there twice, with what is to be put right when it starts said in the older way and
in the newer. ripgrep, fd and jq are the files their projects published for
macOS, taken only if every byte is as it was when they were first looked at.
They only ever run inside WolfOS.
"""
from __future__ import annotations

from pathlib import Path
import shutil
import subprocess
import sys
import tarfile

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
]


def tool(name: str) -> str:
    """LLVM's tools are also called by their version."""
    for known in (name, *(f"{name}-{version}" for version in range(21, 14, -1))):
        if found := shutil.which(known):
            return found
    raise ValueError(f"{name} is not on this machine")


def build(out: Path, name: str, source: str, system: str, *words: str) -> None:
    thing = out / f"{name}.o"
    subprocess.run([tool("clang"), "-target", f"x86_64-apple-macos{system}", "-O1", "-Wall", "-Wextra", "-Werror", "-nostdinc", "-fno-builtin",
                    "-c", str(SOURCE / source), "-o", str(thing)], check=True)
    subprocess.run([tool("ld64.lld"), "-arch", "x86_64", "-platform_version", "macos", system, system, "-undefined", "dynamic_lookup", *words,
                    "-o", str(out / name), str(thing), str(SOURCE / "libSystem.tbd")], check=True)
    thing.unlink()


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    try:
        for name in ("check", "into", "crash"):
            build(out, name, f"{name}.c", "10.15")
        build(out, "chained", "check.c", "11.0", "-fixup_chains")
        for name, url, sha256, part in PUBLISHED:
            (out / name).write_bytes(inside(checked(fetch(url), sha256, None), part))
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print(f"Programs for macOS in {out}: {', '.join(sorted(p.name for p in out.iterdir()))}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
