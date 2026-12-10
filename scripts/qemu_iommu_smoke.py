#!/usr/bin/env python3
"""Boot the isolated Intel VT-d probe on QEMU's emulated IOMMU."""

import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_IOMMU_CAPS_OK "
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
BUS_MASTER_DISABLED = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"
PCI_QUIESCED = "WOLFOS_QEMU_IOMMU_PCI_QUIESCED "
HARDWARE_STEPS = "root_context=1 invalidation=1 dma_isolation=1 recovery=1 setup_writes=3 te=0 bme=0 test_dma_fault=1 production_dma=0"


def main(argv=None) -> int:
    arguments = sys.argv[1:] if argv is None else argv
    if len(arguments) != 1 or not Path(arguments[0]).is_file():
        print("Usage: qemu_iommu_smoke.py ISO")
        return 2

    with tempfile.TemporaryDirectory(prefix="wolfos-iommu-") as directory:
        serial_log = Path(directory) / "serial.log"
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults",
            "-m", "512M", "-smp", "1",
            "-vga", "std",
            "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
            "-device", "edu",
            "-cdrom", str(Path(arguments[0]).resolve()), "-boot", "d",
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
            or output.count(PCI_QUIESCED) < 2
            or HARDWARE_STEPS not in output
            or "WOLFOS_QEMU_IOMMU_REVOKE_OK domain=1 publish_iotlb=1 revoke_iotlb=1 target_released=1 bme=0 te=0" not in output
            or "WOLFOS_QEMU_IOMMU_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0 te=0" not in output
            or "WOLFOS_QEMU_IOMMU_STALE_REJECT_OK stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0" not in output
            or "WOLFOS_QEMU_IOMMU_STALE_FAULT " not in output
            or "fault_addr=0x2000" not in output
            or "bme_disabled=1 te_disabled=1" not in output
            or "WOLFOS_QEMU_IOMMU_TIMEOUT_RECOVERY_OK injected=zero_budget te=0 bme=0" not in output
            or "iommu_enabled=1" in output
            or result.returncode != 33
        ):
            print(f"FAIL: no complete VT-d/EDU isolation proof; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1

    print("PASS: QEMU ACPI DMAR, VT-d root/context, authorized EDU copy, domain IOTLB revocation, "
          "hardware stale-translation rejection, plus an EDU DMA fault record; EDU bus mastering "
          "and translation restored off.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
