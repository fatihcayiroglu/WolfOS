#!/usr/bin/env python3
"""Require WolfOS's AHCI driver core to work behind an AMD-Vi domain (ADR-0399).

The validator attaches the same 1 MiB patterned image as ahci_driver_smoke.py
to port 0 of q35's ICH9 AHCI, adds QEMU's emulated AMD IOMMU and its EDU test
device, and boots the ahci-amdvi-smoke kernel. The checks shared with the
NVMe flavor are in amdvi_driver_proof.py; the AHCI driver's own line is
checked as ahci_iommu_smoke.py checks it. After QEMU exits the validator
checks the image itself: the written page holds the kernel's pattern and
nothing else changed.
"""
from pathlib import Path
import sys
import tempfile

import amdvi_driver_proof as proof
from ahci_driver_smoke import SERIAL, check_image, make_image
from ahci_iommu_smoke import DATA_B, DRIVER, FRAMES, check_driver

AHCI = proof.Driver("AHCI", "ahci", FRAMES, DATA_B, DRIVER, check_driver)


def check_evidence(output: str) -> str | None:
    return proof.check_evidence(AHCI, output)


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ahci-amdvi-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "sata.img"
        before = make_image()
        disk.write_bytes(before)
        result = proof.boot(iso, serial, [
            "-drive", f"file={disk},if=none,id=sata,format=raw",
            "-device", f"ide-hd,drive=sata,bus=ide.0,serial={SERIAL}",
        ])
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        if isinstance(result, str):
            print(f"FAIL: AHCI AMD-Vi smoke: {result}")
            return False
        problem = check_evidence(output)
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            problem = check_image(before, disk.read_bytes(), int(DRIVER.search(output).group(5)))
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            "PASS: after the EDU proof shut the AMD-Vi unit down, the AHCI driver ran entirely "
            "on translated addresses behind it, each frame published and revoked with sealed "
            "invalidation evidence and nothing in the event log; a read aimed at unmapped "
            "physical RAM and a read at a revoked buffer left both frames untouched; the "
            "domain was detached, the unit shut down and the host found the written page in "
            "the image"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ahci_amdvi_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
