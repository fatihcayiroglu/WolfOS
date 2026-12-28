#!/usr/bin/env python3
"""Keys and signatures for WolfOS kernels (ADR-0459).

    wolfos_sign.py keygen private.pem [--passphrase]
    wolfos_sign.py key --number 1 private.pem          # a line for boot/image-keys.txt
    wolfos_sign.py sign --key private.pem --number 1 --version 1 KERNEL KERNEL.sig
    wolfos_sign.py check --keys boot/image-keys.txt KERNEL KERNEL.sig

Make the key on a machine of your own and keep the private file there: whoever
has it can sign kernels your disks start. The private half never goes into the
repository or a build machine. The cryptography is openssl's.
"""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

#: As `image/src/lib.rs` has them.
DOMAIN = b"WolfOS system image v1\0"
MANIFEST = struct.Struct("<4sBQQ32sI")
#: What openssl puts before the 32 bytes of an Ed25519 public key.
PUBLIC_PREFIX = bytes.fromhex("302a300506032b6570032100")


class SignError(Exception):
    pass


def openssl(*args: str, terminal: bool = False) -> bytes:
    # openssl asks for a passphrase on the terminal itself.
    result = subprocess.run(["openssl", *args], stdout=subprocess.PIPE, stderr=None if terminal else subprocess.PIPE)
    if result.returncode:
        raise SignError(f"openssl {args[0]} failed: {(result.stderr or b'').decode(errors='replace').strip()}")
    return result.stdout


def keygen(private: Path, passphrase: bool) -> None:
    if private.exists():
        raise SignError(f"{private} exists and is left as it is")
    # Nobody else may read it, from its first byte on.
    old = os.umask(0o077)
    try:
        openssl("genpkey", "-algorithm", "ed25519", *(["-aes256"] if passphrase else []), "-out", str(private), terminal=True)
    finally:
        os.umask(old)


def public_key(private: Path) -> bytes:
    der = openssl("pkey", "-in", str(private), "-pubout", "-outform", "DER", terminal=True)
    if len(der) != 44 or not der.startswith(PUBLIC_PREFIX):
        raise SignError(f"{private} is no Ed25519 key")
    return der[12:]


def read_keys(path: Path) -> dict[int, bytes]:
    keys = {}
    for line in path.read_text().splitlines():
        if line.strip() and not line.strip().startswith("#"):
            number, key = line.split()
            if int(number) in keys or not 0 < int(number) < 1 << 32 or len(bytes.fromhex(key)) != 32:
                raise SignError(f"{path}: {line!r}")
            keys[int(number)] = bytes.fromhex(key)
    return keys


def manifest(kernel: bytes, number: int, version: int) -> bytes:
    if not kernel.startswith(b"\x7fELF"):
        raise SignError("that is no kernel")
    if not 0 < number < 1 << 32 or not 0 < version < 1 << 64:
        raise SignError("the key's number and the version start at 1")
    return MANIFEST.pack(b"WSIM", 1, version, len(kernel), hashlib.sha256(kernel).digest(), number)


def sign(kernel: bytes, private: Path, number: int, version: int) -> bytes:
    head = manifest(kernel, number, version)
    with tempfile.TemporaryDirectory(prefix="wolfos-sign-") as tmp:
        message = Path(tmp) / "message"
        message.write_bytes(DOMAIN + head)
        signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", str(private), "-in", str(message), terminal=True)
    signed = head + signature
    # Read back with the public half, before anyone relies on it.
    check(kernel, signed, {number: public_key(private)})
    return signed


def check(kernel: bytes, signed: bytes, keys: dict[int, bytes]) -> int:
    """The security version, if one of `keys` signed exactly this kernel."""
    if len(signed) != MANIFEST.size + 64:
        raise SignError("that is no signature file")
    _, _, version, _, _, number = MANIFEST.unpack(signed[:MANIFEST.size])
    if number not in keys:
        raise SignError(f"key {number} is not trusted")
    if signed[:MANIFEST.size] != manifest(kernel, number, version):
        raise SignError("it was made for another kernel")
    with tempfile.TemporaryDirectory(prefix="wolfos-sign-") as tmp:
        names = {}
        for name, data in (("message", DOMAIN + signed[:MANIFEST.size]), ("signature", signed[MANIFEST.size:]),
                           ("key", PUBLIC_PREFIX + keys[number])):
            names[name] = Path(tmp) / name
            names[name].write_bytes(data)
        try:
            openssl("pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER", "-inkey", str(names["key"]),
                    "-sigfile", str(names["signature"]), "-in", str(names["message"]))
        except SignError as why:
            raise SignError("the signature is wrong") from why
    return version


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("keygen")
    make.add_argument("private", type=Path)
    make.add_argument("--passphrase", action="store_true")
    show = commands.add_parser("key")
    show.add_argument("private", type=Path)
    show.add_argument("--number", type=int, required=True)
    put = commands.add_parser("sign")
    put.add_argument("--key", type=Path, required=True)
    put.add_argument("--number", type=int, required=True)
    put.add_argument("--version", type=int, required=True)
    look = commands.add_parser("check")
    look.add_argument("--keys", type=Path, required=True)
    for each in (put, look):
        each.add_argument("kernel", type=Path)
        each.add_argument("signature", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "keygen":
            keygen(args.private, args.passphrase)
            print(f"made {args.private}; keep it secret and keep a copy")
        elif args.command == "key":
            print(args.number, public_key(args.private).hex())
        elif args.command == "sign":
            args.signature.write_bytes(sign(args.kernel.read_bytes(), args.key, args.number, args.version))
            print(f"signed {args.kernel} with key {args.number}, security version {args.version}")
        else:
            version = check(args.kernel.read_bytes(), args.signature.read_bytes(), read_keys(args.keys))
            print(f"{args.kernel} is signed, security version {version}")
    except (SignError, OSError, ValueError) as why:
        print(f"wolfos_sign: {why}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
