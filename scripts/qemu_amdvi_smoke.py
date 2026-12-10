#!/usr/bin/env python3
"""Boot the isolated AMD-Vi IVRS/scope and read-only MMIO probe in QEMU."""

import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 dma=0 bus_master=0"
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
PCI_SAFE = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"


def get_qemu_amd_iommu_props() -> list[str]:
    """Query QEMU for supported amd-iommu device properties."""
    try:
        result = subprocess.run(
            ["qemu-system-x86_64", "-device", "amd-iommu,help"],
            capture_output=True, text=True, timeout=10, check=False,
        )
        props = []
        for line in result.stdout.splitlines():
            line = line.strip()
            if not line or "=" not in line:
                continue
            # Handle both formats:
            # 1. Indented: "  intremap=on|off"
            # 2. Prefixed: "amd-iommu.intremap=on|off"
            prop_part = line.split("=")[0].strip()
            # Remove device prefix if present (e.g., "amd-iommu.intremap" -> "intremap")
            if "." in prop_part:
                prop_part = prop_part.split(".")[-1]
            props.append(prop_part)
        return props
    except (FileNotFoundError, subprocess.TimeoutExpired):
        return []


def get_qemu_version() -> str:
    """Get QEMU version string."""
    try:
        result = subprocess.run(
            ["qemu-system-x86_64", "--version"],
            capture_output=True, text=True, timeout=5, check=False,
        )
        return result.stdout.strip().splitlines()[0] if result.stdout else "unknown"
    except (FileNotFoundError, subprocess.TimeoutExpired):
        return "unknown"


ISA_DEBUG_EXIT_SUCCESS = 33


def build_amd_iommu_device_args(props: list[str]) -> list[str]:
    """Build -device amd-iommu arguments using supported properties."""
    # Preferred properties in order of preference
    preferred = ["dma-remap", "intremap", "iommu-platform"]
    args = []
    for prop in preferred:
        if prop in props:
            args.append(f"{prop}=on")
    if not args:
        # Fallback: try without properties if none recognized
        return ["amd-iommu"]
    # Single argument: "amd-iommu,prop1=on,prop2=on" (not split across multiple -device args)
    return [f"amd-iommu,{','.join(args)}"]


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_amdvi_smoke.py ISO")
        return 2

    qemu_version = get_qemu_version()
    print(f"QEMU version: {qemu_version}")

    amd_iommu_props = get_qemu_amd_iommu_props()
    print(f"AMD IOMMU properties: {amd_iommu_props}")

    amd_iommu_args = build_amd_iommu_device_args(amd_iommu_props)
    print(f"Using AMD IOMMU args: {amd_iommu_args}")

    with tempfile.TemporaryDirectory(prefix="wolfos-amdvi-") as directory:
        serial_log = Path(directory) / "serial.log"
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults",
            "-m", "512M", "-smp", "1",
            "-vga", "std",
        ]
        command.extend(["-device"] + amd_iommu_args)
        command.extend([
            "-device", "edu",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ])
        try:
            result = subprocess.run(
                command, capture_output=True, timeout=90, check=False, text=True,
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
            or result.returncode != ISA_DEBUG_EXIT_SUCCESS
        ):
            print(f"FAIL: no complete AMD-Vi read-only probe; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1

    print("PASS: QEMU IVRS EDU scope, AMD-Vi MMIO snapshot and exact UC/NX map rollback; "
          "translation, command processing and PCI bus mastering remained disabled.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
