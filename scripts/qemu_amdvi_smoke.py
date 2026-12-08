#!/usr/bin/env python3
"""Boot the isolated AMD-Vi IVRS/scope and read-only MMIO probe in QEMU."""

import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 dma=0 bus_master=0"
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
PCI_SAFE = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_amdvi_smoke.py ISO")
        return 2

    with tempfile.TemporaryDirectory(prefix="wolfos-amdvi-") as directory:
        serial_log = Path(directory) / "serial.log"
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults",
            "-m", "512M", "-smp", "1",
            "-vga", "std",
            "-device", "amd-iommu,dma-remap=on,intremap=on",
            "-device", "edu",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(
                command, capture_output=True, timeout=90, check=False,
            )
        except (FileNotFoundError, subprocess.TimeoutExpired) as error:
            print(f"FAIL: QEMU AMD-Vi probe: {error}")
            print(serial_log.read_text(errors="replace") if serial_log.exists() else "")
            return 1

        output = serial_log.read_text(errors="replace") if serial_log.exists() else ""
        print(output)
        if (
            SUCCESS not in output
            or "WOLFOS_QEMU_AMDVI_REGS " not in output
            or "WOLFOS_QEMU_AMDVI_COMMANDS_OK " not in output
            or FAIL_CLOSED_POLICY not in output
            or PCI_SAFE not in output
            or "WOLFOS_ACPI_IVRS_OK " not in output
            or "WOLFOS_QEMU_AMDVI_FAIL" in output
            or result.returncode != 33
        ):
            print(f"FAIL: no complete AMD-Vi read-only probe; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1

    print("PASS: QEMU IVRS EDU scope, AMD-Vi MMIO snapshot and exact UC/NX map rollback; "
          "translation, command processing and PCI bus mastering remained disabled.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
