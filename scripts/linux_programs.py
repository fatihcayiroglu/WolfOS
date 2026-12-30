#!/usr/bin/env python3
"""Put the Linux programs WolfLinux is tested with into a folder (ADR-0541).

`check`, `into` and `crash` are built here from tests/linux, by GCC as every
program for Linux is; `check` twice, with the C library inside it and beside it.
It is also run here, on Linux itself: what it expects is what Linux does.
ripgrep, fd and jq are the files their projects published, taken only if every
byte is as it was when they were first looked at. They only ever run inside
WolfOS.
"""
from __future__ import annotations

import io
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile

from windows_programs import checked, fetch

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "tests/linux"
# Name, where from, SHA-256 of what is there, and the file in the archive.
PUBLISHED = [
    ("rg", "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz",
     "4cf9f2741e6c465ffdb7c26f38056a59e2a2544b51f7cc128ef28337eeae4d8e", "ripgrep-14.1.1-x86_64-unknown-linux-musl/rg"),
    ("fd", "https://github.com/sharkdp/fd/releases/download/v10.2.0/fd-v10.2.0-x86_64-unknown-linux-musl.tar.gz",
     "d9bfa25ec28624545c222992e1b00673b7c9ca5eb15393c40369f10b28f9c932", "fd-v10.2.0-x86_64-unknown-linux-musl/fd"),
    ("jq", "https://github.com/jqlang/jq/releases/download/jq-1.7.1/jq-linux-amd64",
     "5942c9b0934e510ee61eb3e30273f1b3fe2590df93933a93d7c58b81d19c8ff5", None),
]
LOADER = "/lib64/ld-linux-x86-64.so.2"


def compile_(name: str, out: Path, *words: str) -> None:
    source = SOURCE / f"{name}.c"
    subprocess.run(["gcc", "-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror", *words, "-o", str(out), str(source), "-lm", "-lpthread"], check=True)


def libraries(program: Path) -> list[str]:
    """The libraries a program of ours names."""
    text = subprocess.run(["readelf", "-dW", str(program)], check=True, capture_output=True, text=True).stdout
    return re.findall(r"\(NEEDED\).*\[(.+)\]", text)


def build(out: Path) -> None:
    for name in ("check", "into", "crash"):
        compile_(name, out / name, "-static-pie", "-fPIE", "-s")
    compile_("check", out / "dcheck", "-pie", "-fPIE", "-s")
    folder = out / "lib"
    folder.mkdir(exist_ok=True)
    (folder / Path(LOADER).name).write_bytes(Path(LOADER).read_bytes())
    for library in libraries(out / "dcheck"):
        found = subprocess.run(["gcc", f"-print-file-name={library}"], check=True, capture_output=True, text=True).stdout.strip()
        (folder / library).write_bytes(Path(found).read_bytes())
    for name in ("check", "dcheck"):
        with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
            done = subprocess.run([str((out / name).resolve())], cwd=tmp, timeout=120, capture_output=True, text=True)
        if done.returncode != 42:
            raise ValueError(f"{name} ended with {done.returncode} on Linux itself:\n{done.stdout}{done.stderr}")


def inside(content: bytes, name: str | None) -> bytes:
    if name is None:
        return content
    with tarfile.open(fileobj=io.BytesIO(content), mode="r:gz") as archive:
        member = archive.extractfile(name)
        if member is None:
            raise ValueError(f"{name} is not a file in the archive")
        return member.read()


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} FOLDER", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    try:
        build(out)
        for name, url, sha256, part in PUBLISHED:
            (out / name).write_bytes(inside(checked(fetch(url), sha256, None), part))
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print(f"Linux programs in {out}: {', '.join(sorted(p.name for p in out.iterdir()))}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
