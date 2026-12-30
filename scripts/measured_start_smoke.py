#!/usr/bin/env python3
"""QEMU acceptance for a passphrase that also asks how the machine started
(ADR-0539).

WolfOS is installed from a CD whose WolfStart trusts a key made for this run,
on a machine with UEFI firmware (OVMF) and a TPM (swtpm). `vault set start` is
refused where the start says little: when the CD started the machine. Started
from the disk it takes a passphrase; the next start opens with it, and so does
the start after an update of the kernel. Another WolfStart, another way to
start or, before that, another configuration of the bootloader does not get as
far: the right passphrase opens nothing, and the recovery key does. This proves
nothing about physical devices."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, USB, Desktop
from qemu_desktop_hibernate_smoke import DISK_BYTES, PHRASE, WRONG, Tpm, command, recovery_key, say
from qemu_desktop_install_smoke import KEYS_MAGIC, newer_iso
import wolfos_sign

FIRMWARE = Path("/usr/share/OVMF")
CONFIG = b"timeout: 3\neditor_enabled: no\n"


def starts(folder: Path) -> tuple[list[bytes], Path]:
    """Two WolfStarts that trust a key made for this run, the second another
    one too, and the key."""
    key, other = folder / "private.pem", folder / "other.pem"
    made = []
    for number, each in enumerate((key, other), 1):
        wolfos_sign.keygen(each, passphrase=False)
        keys = folder / "keys.txt"
        with keys.open("a") as file:
            file.write(f"{number} {wolfos_sign.public_key(each).hex()}\n")
        # Beside the one `make iso` built, which stays as it is.
        target = Path("out/start-with-key")
        subprocess.run(["cargo", "build", "--release", "--target", "x86_64-unknown-none", "--target-dir", str(target),
                        "-p", "wolfos-start", "--bin", "wolfos-start"],
                       check=True, capture_output=True, env={**os.environ, "WOLFOS_IMAGE_KEYS": str(keys)})
        made.append((target / "x86_64-unknown-none/release/wolfos-start").read_bytes())
    if made[0] == made[1] or any(KEYS_MAGIC not in start for start in made):
        raise ValueError("WolfStart was built without the keys")
    return made, key


class Machine:
    def __init__(self, root: Path, tpm: Tpm):
        self.root, self.tpm = root, tpm
        self.disk, self.variables = root / "disk.img", root / "variables.fd"
        with self.disk.open("wb") as file:
            file.truncate(DISK_BYTES)
        shutil.copyfile(FIRMWARE / "OVMF_VARS_4M.fd", self.variables)

    def devices(self, cd: Path | None, uefi: bool) -> list[str]:
        firmware = ["-drive", f"if=pflash,format=raw,readonly=on,file={FIRMWARE}/OVMF_CODE_4M.fd",
                    "-drive", f"if=pflash,format=raw,file={self.variables}"] if uefi else []
        medium = ["-drive", f"if=none,id=cd0,file={cd},format=raw,media=cdrom,readonly=on",
                  "-device", "ide-cd,drive=cd0,bus=ide.1,bootindex=0"] if cd else []
        return [*firmware, *UNIT_DEVICE, *USB, *medium, "-drive", f"file={self.disk},format=raw,if=none,id=disk",
                "-device", "nvme,serial=WOLFDESK,drive=disk,bootindex=1", *self.tpm.start()]

    def run(self, part, cd: Path | None = None, uefi: bool = True) -> str:
        desktop = Desktop(None, self.root, self.devices(cd, uefi))
        try:
            part(desktop)
            return desktop.text()
        except BaseException:
            print(desktop.text()[-6000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()

    def stops(self) -> None:
        """This start does not even reach WolfStart."""
        control = self.root / "qmp.sock"
        control.unlink(missing_ok=True)
        process = subprocess.Popen(["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std", "-nic", "none",
                                    "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot", *self.devices(None, True)],
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        try:
            output, _ = process.communicate(timeout=45)
        except subprocess.TimeoutExpired:
            process.kill()
            output, _ = process.communicate()
        if b"BdsDxe: starting" not in output or b"WOLFOS" in output:
            raise ValueError(f"with another configuration: {output[-2000:].decode(errors='replace')}")


def runs(desktop, line: str, name: str) -> None:
    desktop.enter(line, f"WOLFOS_DESKTOP_COMMAND name={name}\r\n")


def shut_out(desktop, key: str) -> None:
    """The right passphrase is not enough here; the recovery key is."""
    start = len(desktop.output)
    command(desktop.qmp, PHRASE)
    desktop.wait("WOLFOS_VAULT_NOT_TRIED reason=the machine did not start as it did", start)
    # What could not be tried is still there.
    desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": "esc"}])
    time.sleep(0.5)
    say(desktop, key, "unlock", "open", True)


def choose(desktop, purpose: str, opens: str = PHRASE) -> None:
    runs(desktop, "vault set start", "vault")
    if purpose == "replace":
        say(desktop, opens, purpose, "next", True)
    command(desktop.qmp, PHRASE)
    time.sleep(0.5)
    say(desktop, PHRASE, purpose, "kept", True)


def proof(iso_root: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-measured-") as folder, Tpm(Path(folder), "tpm-crb") as tpm:
        root = Path(folder)
        (first, second), key = starts(root)
        old, new, other = (newer_iso(iso_root, root, name, start, key) for name, start in (("old", first), ("new", first), ("other", second)))
        machine, kept, wrong = Machine(root, tpm), [], []

        def install(desktop) -> None:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            runs(desktop, "disk install", "disk_install")
            desktop.wait("WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            runs(desktop, "vault set start", "vault")
            time.sleep(1)
            # Nothing was asked for: this is a command.
            runs(desktop, "ls", "ls")
            desktop.halt()

        def sets(desktop) -> None:
            choose(desktop, "set")
            kept.append(recovery_key(desktop, root, PHRASE, True))
            desktop.halt()

        def opens(desktop) -> None:
            # Once only: swtpm takes three wrong ones, whenever they come.
            if not wrong:
                wrong.append(say(desktop, WRONG, "unlock", "wrong", True))
            say(desktop, PHRASE, "unlock", "open", True)
            desktop.halt()

        def by_paper(line: str, name: str):
            def part(desktop) -> None:
                shut_out(desktop, kept[0])
                runs(desktop, line, name)
                desktop.halt()
            return part

        def again(desktop) -> None:
            shut_out(desktop, kept[0])
            # What opens now is the recovery key, for this too.
            choose(desktop, "replace", kept[0])
            desktop.halt()

        machine.run(install, old)
        machine.run(sets)
        machine.run(opens)
        print("PASS: a passphrase set for this start opened after the next one", flush=True)
        machine.run(by_paper("disk update", "disk_update"), new)
        after = [line for line in machine.run(opens).splitlines() if "WOLFOS_START" in line or "system=" in line]
        if not any("WOLFOS_START slot=b" in line for line in after):
            raise ValueError(f"the new kernel was not started: {after}")
        print("PASS: started from a CD only the recovery key opened, and after an update of the kernel the passphrase did", flush=True)
        machine.run(by_paper("ls", "ls"), uefi=False)
        print("PASS: started through a BIOS only the recovery key opened", flush=True)
        whole = machine.disk.read_bytes()
        if whole.count(CONFIG) < 2:
            raise ValueError("the configurations are not on the disk")
        machine.disk.write_bytes(whole.replace(CONFIG, CONFIG.replace(b"3", b"9")))
        machine.stops()
        machine.disk.write_bytes(whole)
        print("PASS: the bootloader did not start with another configuration", flush=True)
        machine.run(by_paper("disk trust", "disk_trust"), other)
        machine.run(again)
        machine.run(opens)
        print("PASS: with another WolfStart only the recovery key opened, until the passphrase was set for it", flush=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--iso-root", type=Path, required=True)
    arguments = parser.parse_args()
    try:
        proof(arguments.iso_root)
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
