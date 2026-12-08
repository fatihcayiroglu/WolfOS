#!/usr/bin/env python3
"""Boot the isolated Intel VT-d probe on QEMU's emulated IOMMU."""

import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_IOMMU_CAPS_OK "
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
BUS_MASTER_DISABLED = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"
HARDWARE_STEPS = "root_context=1 invalidation=1 control_writes=3 te=0 bme=0 dma=0"


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_iommu_smoke.py ISO")
        return 2

    with tempfile.TemporaryDirectory(prefix="wolfos-iommu-") as directory:
        serial_log = Path(directory) / "serial.log"
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults",
            "-m", "512M", "-smp", "1",
            "-vga", "std",
            "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(
                command, capture_output=True, timeout=90, check=False,
            )
        except (FileNotFoundError, subprocess.TimeoutExpired) as error:
            print(f"FAIL: QEMU Intel VT-d probe: {error}")
            print(serial_log.read_text(errors="replace") if serial_log.exists() else "")
            return 1

        output = serial_log.read_text(errors="replace") if serial_log.exists() else ""
        print(output)
        if (
            SUCCESS not in output
            or "dma=0" not in output
            or FAIL_CLOSED_POLICY not in output
            or BUS_MASTER_DISABLED not in output
            or HARDWARE_STEPS not in output
            or "iommu_enabled=1" in output
            or result.returncode != 33
        ):
            print(f"FAIL: no bounded real VT-d capability probe; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1

    print("PASS: QEMU ACPI DMAR, real VT-d capability reads, root/context "
          "programming and invalidation completion; DMA and translation stayed disabled.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
