#!/usr/bin/env python3
"""Packages for WolfPkg, signed by their publisher (ADR-0417, ADR-0536).

    wolfos_sign.py keygen private.pem [--passphrase]
    wolfpkg.py publisher --key private.pem NAME [ADDRESS]   # the file for `pkg trust FILE`
    wolfpkg.py pack --key private.pem --name NAME --version 1.2.3 [--allow PERMISSION]... PROGRAM.elf NAME.wpkg
    wolfpkg.py show NAME.wpkg
    wolfpkg.py catalog --key private.pem --serial N FOLDER   # then put FOLDER at ADDRESS

A catalog (ADR-0537) offers each NAME-VERSION.wpkg of its folder, which has to
be the publisher's own, with the first line of NAME.txt about it and, if there
is one, the second line in Turkish. Each new catalog needs a higher serial.

Keep the private key on a machine of your own. Whoever has it can upgrade every
program its publisher installed on the machines that trust them. The
cryptography is openssl's.
"""
from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import re
import struct
import sys
import tempfile

from wolfos_sign import PUBLIC_PREFIX, SignError, openssl, public_key

#: As `kernel/src/wolfpkg.rs` has them: what is signed, then the signature.
HEAD = struct.Struct("<4sHH16sIIII32s32s")
MAX_PROGRAM = 1 << 20
PERMISSIONS = {"files": 1, "network": 2, "microphone": 4, "camera": 8}
#: As `user/web/src/catalog.rs` has them.
CATALOG = b"WolfPkg catalog v1\0"
MOST_ITEMS, MOST_WORDS = 256, 72
NAME = re.compile(r"[a-z][a-z0-9-]{0,15}")


def sign_bytes(message: bytes, private: Path) -> bytes:
    """An Ed25519 signature, read back with the public half before anyone
    relies on it."""
    with tempfile.TemporaryDirectory(prefix="wolfpkg-") as folder:
        file = Path(folder) / "message"
        file.write_bytes(message)
        signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", str(private), "-in", str(file), terminal=True)
    verify(message, signature, public_key(private))
    return signature


def verify(message: bytes, signature: bytes, key: bytes) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfpkg-") as folder:
        paths = {}
        for name, data in {"message": message, "signature": signature, "key": PUBLIC_PREFIX + key}.items():
            paths[name] = str(Path(folder) / name)
            Path(paths[name]).write_bytes(data)
        try:
            openssl("pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER", "-inkey", paths["key"],
                    "-sigfile", paths["signature"], "-in", paths["message"])
        except SignError as why:
            raise SignError("the signature is wrong") from why


def packed_version(text: str) -> int:
    if not re.fullmatch(r"\d{1,5}\.\d{1,3}\.\d{1,3}", text):
        raise SignError(f"{text!r} is no version such as 1.2.3")
    major, minor, patch = map(int, text.split("."))
    if major > 0xffff or minor > 0xff or patch > 0xff or not major | minor | patch:
        raise SignError(f"version {text} is out of range")
    return major << 16 | minor << 8 | patch


def version_text(version: int) -> str:
    return f"{version >> 16}.{version >> 8 & 0xff}.{version & 0xff}"


def named(name: str) -> str:
    if not NAME.fullmatch(name):
        raise SignError(f"{name!r}: a name is up to 16 small letters, digits and hyphens")
    return name


def publisher(private: Path, name: str, address: str = "") -> bytes:
    if len(address) > 100 or not all("!" <= letter <= "~" for letter in address):
        raise SignError("the address is not one")
    return " ".join([public_key(private).hex(), named(name), *([address] if address else [])]).encode() + b"\n"


def pack(program: bytes, name: str, version: str, allow: list[str], private: Path) -> bytes:
    if not program.startswith(b"\x7fELF") or len(program) > MAX_PROGRAM:
        raise SignError("the program is no ELF file of up to 1 MiB")
    wanted = 0
    for permission in allow:
        wanted |= PERMISSIONS[permission]
    head = HEAD.pack(b"WPKG", 1, 1, named(name).encode(), packed_version(version), wanted, len(program), 0,
                     hashlib.sha256(program).digest(), public_key(private))
    return head + sign_bytes(head, private) + program


def show(package: bytes) -> dict:
    """What is in a package whose digest and signature are right."""
    if len(package) < HEAD.size + 64:
        raise SignError("that is no package")
    magic, form, flags, name, version, wanted, size, zero, digest, key = HEAD.unpack_from(package)
    program = package[HEAD.size + 64:]
    if (magic, form, flags, zero) != (b"WPKG", 1, 1, 0) or len(program) != size:
        raise SignError("that is no signed package")
    if hashlib.sha256(program).digest() != digest:
        raise SignError("its program was changed")
    verify(package[:HEAD.size], package[HEAD.size:HEAD.size + 64], key)
    return {"name": named(name.rstrip(b"\0").decode()), "version": version_text(version), "bytes": size, "key": key.hex(),
            "allow": [permission for permission, bit in PERMISSIONS.items() if wanted & bit]}


def words(line: str) -> str:
    if not line or line != line.strip() or len(line) > MOST_WORDS or not line.isprintable():
        raise SignError(f"{line!r}: a package is told of in 1 to {MOST_WORDS} letters")
    return line


def catalog(folder: Path, serial: int, private: Path) -> bytes:
    """The folder's packages, signed. The newest version of each is offered."""
    if not 0 < serial < 1 << 64:
        raise SignError("a serial starts at 1")
    newest: dict[str, tuple[int, str]] = {}
    own = public_key(private).hex()
    for file in sorted(folder.glob("*.wpkg")):
        package = file.read_bytes()
        told = show(package)
        if told["key"] != own:
            raise SignError(f"{file.name} is another publisher's")
        if file.name != f"{told['name']}-{told['version']}.wpkg":
            raise SignError(f"{file.name} has to be called {told['name']}-{told['version']}.wpkg")
        about = (folder / f"{told['name']}.txt").read_text(encoding="utf-8").splitlines()
        allow = sum(PERMISSIONS[permission] for permission in told["allow"])
        line = f"{told['name']} {told['version']} {allow:#x} {len(package)} {hashlib.sha256(package).hexdigest()} {words(about[0] if about else '')}\n"
        if len(about) > 1:
            line += f"tr {words(about[1])}\n"
        newest[told["name"]] = max(newest.get(told["name"], (0, "")), (packed_version(told["version"]), line))
    if len(newest) > MOST_ITEMS:
        raise SignError(f"a catalog offers up to {MOST_ITEMS} packages")
    text = f"wolfpkg-catalog 1\nserial {serial}\n{''.join(line for _, line in newest.values())}".encode()
    return text + f"signature {sign_bytes(CATALOG + text, private).hex()}\n".encode()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    who = commands.add_parser("publisher")
    who.add_argument("name")
    who.add_argument("address", nargs="?", default="")
    make = commands.add_parser("pack")
    make.add_argument("--name", required=True)
    make.add_argument("--version", required=True)
    make.add_argument("--allow", action="append", default=[], choices=PERMISSIONS)
    make.add_argument("program", type=Path)
    make.add_argument("package", type=Path)
    offer = commands.add_parser("catalog")
    offer.add_argument("--serial", type=int, required=True)
    offer.add_argument("folder", type=Path)
    for each in (who, make, offer):
        each.add_argument("--key", type=Path, required=True)
    look = commands.add_parser("show")
    look.add_argument("package", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "publisher":
            sys.stdout.write(publisher(args.key, args.name, args.address).decode())
        elif args.command == "pack":
            args.package.write_bytes(pack(args.program.read_bytes(), args.name, args.version, args.allow, args.key))
            print(f"packed {args.package}")
        elif args.command == "catalog":
            (args.folder / "catalog").write_bytes(catalog(args.folder, args.serial, args.key))
            print(f"made {args.folder / 'catalog'}")
        else:
            for what, value in show(args.package.read_bytes()).items():
                print(f"{what:8} {', '.join(value) or 'nothing' if isinstance(value, list) else value}")
    except (SignError, OSError, ValueError) as why:
        print(f"wolfpkg: {why}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
