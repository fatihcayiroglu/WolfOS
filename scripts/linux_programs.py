#!/usr/bin/env python3
"""Put the Linux programs WolfLinux is tested with into a folder (ADR-0541).

`check`, `family`, `net`, `into`, `crash`, `call`, `window` and `drags` are built here from tests/linux,
by GCC as every program for Linux is; the first three twice, with the C library inside them
and beside them. They are also run here, on Linux itself, and so is `shell.sh`:
what is expected of them is what Linux does. The shell, make, the assembler, the
linker and the like are this machine's own, with the libraries they name.
ripgrep, fd, jq and Ninja are the files their projects published, and Weston's
simple-shm and the library it speaks Wayland by are Ubuntu's, taken only if
every byte is as it was when they were first looked at. They only ever run
inside WolfOS.
"""
from __future__ import annotations

import io
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

import terminal_keys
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
    ("ninja", "https://github.com/ninja-build/ninja/releases/download/v1.12.1/ninja-linux.zip",
     "6f98805688d19672bd699fbbfa2c2cf0fc054ac3df1f0e6a47664d963d530255", "ninja"),
]
LOADER = "/lib64/ld-linux-x86-64.so.2"
# From Ubuntu's packages: a name in our folder, where from, SHA-256, and the file in the package.
POOL = "https://archive.ubuntu.com/ubuntu/pool"
PACKAGED = [
    ("simple-shm", f"{POOL}/universe/w/weston/weston_13.0.0-4build3_amd64.deb",
     "bcf6f344c6d5bede9f3f601be1015b0550fa31dd8c7b3e51ac0fe34702dac73c", "./usr/bin/weston-simple-shm"),
    ("lib/libwayland-client.so.0", f"{POOL}/main/w/wayland/libwayland-client0_1.22.0-2.1build1_amd64.deb",
     "6af0aed41d75149bea22fa468f01eb058ffe3e35ef07ff2f13fb88a90387881d", "./usr/lib/x86_64-linux-gnu/libwayland-client.so.0.22.0"),
    ("lib/libffi.so.8", f"{POOL}/main/libf/libffi/libffi8_3.4.6-1build1_amd64.deb",
     "637e6a7744de08cd331a41f4efd0d24e6ea9064843dea9d1c6ca87bdb5f038a2", "./usr/lib/x86_64-linux-gnu/libffi.so.8.1.4"),
]
# This machine's own, and what they are called there.
OWN = {"sh": "dash", "cat": "cat", "wc": "wc", "head": "head", "rm": "rm", "make": "make", "as": "as", "ld": "ld"}
# Its programs are asked for their ends on Linux.
ENDS = {"check": 42, "family": 43, "net": 44}
POEM = "one wolf\ntwo dogs\nthree wolves\n"


def compile_(name: str, out: Path, *words: str) -> None:
    source = SOURCE / f"{name}.c"
    subprocess.run(["gcc", "-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror", *words, "-o", str(out), str(source), "-lm", "-lpthread"], check=True)


def libraries(program: Path) -> list[str]:
    """The libraries a program or a library names."""
    text = subprocess.run(["readelf", "-dW", str(program)], check=True, capture_output=True, text=True).stdout
    return re.findall(r"\(NEEDED\).*\[(.+)\]", text)


def build(out: Path) -> None:
    for name in (*ENDS, "typed", "into", "crash", "window", "drags"):
        compile_(name, out / name, "-static-pie", "-fPIE", "-s")
    for name in ENDS:
        compile_(name, out / f"d{name}", "-pie", "-fPIE", "-s")
    # It looks for names, which the C library does only beside a program.
    compile_("call", out / "call", "-pie", "-fPIE", "-s")
    for name, own in OWN.items():
        (out / name).write_bytes(Path(shutil.which(own, path="/usr/bin:/bin") or own).read_bytes())
    for name, end in ENDS.items():
        for program in (name, f"d{name}"):
            with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
                done = subprocess.run([str((out / program).resolve())], cwd=tmp, timeout=120, capture_output=True, text=True)
            if done.returncode != end:
                raise ValueError(f"{program} ended with {done.returncode} on Linux itself:\n{done.stdout}{done.stderr}")
    code, said = terminal_keys.on_linux((out / "typed").resolve())
    if code != terminal_keys.END:
        raise ValueError(f"typed ended with {code} on Linux itself:\n{said}")
    with tempfile.TemporaryDirectory(prefix="wolfos-linux-") as tmp:
        (Path(tmp) / "poem").write_text(POEM)
        # By the name it has in WolfOS, as it says that before its complaints.
        (Path(tmp) / "shell.sh").write_bytes((SOURCE / "shell.sh").read_bytes())
        subprocess.run(["/bin/dash", "shell.sh"], cwd=tmp, timeout=120, check=True, env={"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"})
        (out / "shell.said").write_bytes((Path(tmp) / "shell.said").read_bytes())


def bring_libraries(out: Path) -> None:
    """All that the programs name, and what those name."""
    folder = out / "lib"
    folder.mkdir(exist_ok=True)
    (folder / Path(LOADER).name).write_bytes(Path(LOADER).read_bytes())
    # Only programs that are not whole by themselves name any.
    left = {library for path in out.iterdir() if path.is_file() and path.read_bytes()[:4] == b"\x7fELF" for library in libraries(path)}
    done = {Path(LOADER).name}
    while left:
        library = left.pop()
        if library not in {Path(name).name for name, *_ in PACKAGED}:
            found = subprocess.run(["gcc", f"-print-file-name={library}"], check=True, capture_output=True, text=True).stdout.strip()
            (folder / library).write_bytes(Path(found).read_bytes())
        done.add(library)
        left |= set(libraries(folder / library)) - done


def inside(content: bytes, name: str | None) -> bytes:
    if name is None:
        return content
    if zipfile.is_zipfile(io.BytesIO(content)):
        with zipfile.ZipFile(io.BytesIO(content)) as archive:
            return archive.read(name)
    with tarfile.open(fileobj=io.BytesIO(content), mode="r:gz") as archive:
        member = archive.extractfile(name)
        if member is None:
            raise ValueError(f"{name} is not a file in the archive")
        return member.read()


def packaged(package: bytes, name: str) -> bytes:
    """A file in one of Ubuntu's packages."""
    with tempfile.NamedTemporaryFile(suffix=".deb") as file:
        file.write(package)
        file.flush()
        content = subprocess.run(["dpkg-deb", "--fsys-tarfile", file.name], check=True, capture_output=True).stdout
    with tarfile.open(fileobj=io.BytesIO(content), mode="r:") as archive:
        member = archive.extractfile(name)
        if member is None:
            raise ValueError(f"{name} is not a file in the package")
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
        (out / "lib").mkdir(exist_ok=True)
        for name, url, sha256, part in PACKAGED:
            (out / name).write_bytes(packaged(checked(fetch(url), sha256, None), part))
        bring_libraries(out)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.SubprocessError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    print(f"Linux programs in {out}: {', '.join(sorted(p.name for p in out.iterdir()))}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
