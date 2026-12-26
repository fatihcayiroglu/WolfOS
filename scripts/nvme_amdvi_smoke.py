#!/usr/bin/env python3
"""Require WolfOS's NVMe driver core to work behind an AMD-Vi domain (ADR-0399).

The validator attaches the same 1 MiB patterned image as nvme_driver_smoke.py
to QEMU's NVMe controller, adds QEMU's emulated AMD IOMMU and its EDU test
device, and boots the nvme-amdvi-smoke kernel. The checks shared with the
AHCI flavor are in amdvi_driver_proof.py; the NVMe driver's own line is
checked as nvme_iommu_smoke.py checks it. After QEMU exits the validator
checks the image itself: the written page holds the kernel's pattern and
nothing else changed.
"""
from pathlib import Path
import sys
import tempfile

import amdvi_driver_proof as proof
from nvme_driver_smoke import SERIAL, check_image, make_image
from nvme_iommu_smoke import BLOCK_BYTES, DATA_B, DRIVER, FRAMES, check_driver

NVME = proof.Driver("NVME", "nvme", FRAMES, DATA_B, DRIVER, check_driver)


def check_evidence(output: str) -> str | None:
    return proof.check_evidence(NVME, output)


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-nvme-amdvi-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "nvme.img"
        before = make_image()
        disk.write_bytes(before)
        result = proof.boot(iso, serial, [
            "-drive", f"file={disk},if=none,id=nvm,format=raw",
            "-device", f"nvme,serial={SERIAL},drive=nvm",
        ])
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        if isinstance(result, str):
            print(f"FAIL: NVMe AMD-Vi smoke: {result}")
            return False
        problem = check_evidence(output)
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            write_lba = int(DRIVER.search(output).group(6))
            problem = check_image(before, disk.read_bytes(), write_lba, BLOCK_BYTES)
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            "PASS: after the EDU proof shut the AMD-Vi unit down, the NVMe driver ran entirely "
            "on translated addresses behind it, each frame published and revoked with sealed "
            "invalidation evidence and nothing in the event log; a read aimed at unmapped "
            "physical RAM and a read at a revoked buffer left both frames untouched; the "
            "domain was detached, the unit shut down and the host found the written page in "
            "the image"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: nvme_amdvi_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
