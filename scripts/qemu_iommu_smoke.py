#!/usr/bin/env python3
"""Boot the isolated Intel VT-d probe on QEMU's emulated IOMMU."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_IOMMU_CAPS_OK "
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
DETECT = ("WOLFOS_IOMMU_DETECT backend=intel_vtd declared=1 verified=1 rejected=0 "
          "firmware_enabled=0 ready=1 reason=ok iommu_enabled=0 dma=0")
DETECT_UNIT = "WOLFOS_IOMMU_UNIT_OK index=0 backend=intel_vtd segment=0 "
DETECT_UNIT_FIELDS = re.compile(
    rf"{DETECT_UNIT}base=0xfed90000 version=[1-9]\.[0-9]+ guest_width=48 domains=[1-9][0-9]* "
    r"interrupt_remapping=1 firmware_enabled=0 readonly=1 uc=1 unmapped=1"
)
SMOKE_REGISTERS = "WOLFOS_QEMU_IOMMU_REGS "


def validate_detection(output: str) -> bool:
    """Boot detection must confirm the unit read-only before the proof touches it."""
    lines = output.splitlines()
    detect = [index for index, line in enumerate(lines) if line == DETECT]
    units = [index for index, line in enumerate(lines) if line.startswith(DETECT_UNIT)]
    registers = [index for index, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    return (
        len(detect) == 1
        and len(units) == 1
        and DETECT_UNIT_FIELDS.fullmatch(lines[units[0]]) is not None
        and len(registers) >= 1
        and units[0] < detect[0] < registers[0]
        and "WOLFOS_IOMMU_UNIT_REJECT" not in output
        and "WOLFOS_IOMMU_DETECT_ERROR" not in output
    )


BUS_MASTER_DISABLED = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"
PCI_QUIESCED = "WOLFOS_QEMU_IOMMU_PCI_QUIESCED "
HARDWARE_STEPS = "root_context=1 invalidation=1 dma_isolation=1 recovery=1 setup_writes=3 te=0 bme=0 test_dma_fault=1 production_dma=0"
STALE_FAULT = "WOLFOS_QEMU_IOMMU_STALE_FAULT"
STALE_REJECT = "WOLFOS_QEMU_IOMMU_STALE_REJECT_OK"
STALE_SUMMARY = f"{STALE_REJECT} stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0"
PROGRAM = "WOLFOS_QEMU_IOMMU_PROGRAM_OK"
FAULT_FIELDS = re.compile(
    rf"{STALE_FAULT} fsts=0x([0-9a-f]{{1,8}}) fault_addr=0x([0-9a-f]{{1,16}}) "
    r"frcd=0x([0-9a-f]{1,16}) sid=0x([0-9a-f]{1,4}) reason=0x([0-9a-f]{1,2}) read_type=([01])"
)
PROGRAM_FIELDS = re.compile(
    rf"{PROGRAM} root=0x[0-9a-f]{{1,16}} context=0x[0-9a-f]{{1,16}} "
    r"device=0000:([0-9a-f]{2}):([01][0-9a-f])\.([0-7]) "
    r"root_status=1 invalidation_complete=1 timeout_path=bounded_zero_budget te=0 bme=0"
)


ISOLATION = "WOLFOS_QEMU_IOMMU_DMA_ISOLATION_OK "
SHUTDOWN = ("WOLFOS_QEMU_IOMMU_SHUTDOWN_VERIFIED base=0xfed90000 "
            "root_tokens_revoked=1 root_live=0")


def validate_shutdown(output: str) -> bool:
    """The owner's shutdown proof comes once, after the last DMA test."""
    lines = output.splitlines()
    isolation = [i for i, line in enumerate(lines) if line.startswith(ISOLATION)]
    shutdown = [i for i, line in enumerate(lines) if "SHUTDOWN_VERIFIED" in line]
    return (len(isolation) == 1 and len(shutdown) == 1
            and lines[shutdown[0]] == SHUTDOWN and isolation[0] < shutdown[0])


def validate_stale_fault(output: str) -> bool:
    lines = output.splitlines()
    fault_indices = [i for i, line in enumerate(lines) if STALE_FAULT in line]
    summary_indices = [i for i, line in enumerate(lines) if STALE_REJECT in line]
    program_indices = [i for i, line in enumerate(lines) if PROGRAM in line]
    if len(fault_indices) != 1 or len(summary_indices) != 1 or len(program_indices) != 1:
        return False
    fault_index, summary_index, program_index = (
        fault_indices[0], summary_indices[0], program_indices[0]
    )
    if not fault_index < summary_index < program_index or lines[summary_index] != STALE_SUMMARY:
        return False
    fault = FAULT_FIELDS.fullmatch(lines[fault_index])
    program = PROGRAM_FIELDS.fullmatch(lines[program_index])
    if fault is None or program is None:
        return False

    status, address, record, sid, reason, read_type = (int(value, 16) for value in fault.groups())
    bus, device, function = (int(value, 16) for value in program.groups())
    expected_sid = (bus << 8) | (device << 3) | function
    # FRCD.F/T indicate a present read fault. Use the SID and reason from
    # that same raw record and match them against its decoded fields.
    return (status & 0x3 == 0x2 and address == 0x2000
            and record >> 62 == 0x3 and sid == (record & 0xffff) == expected_sid
            and reason == ((record >> 32) & 0xff) == 6 and read_type == 1)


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
            or not validate_detection(output)
            or "dma=0" not in output
            or FAIL_CLOSED_POLICY not in output
            or BUS_MASTER_DISABLED not in output
            or output.count(PCI_QUIESCED) < 2
            or HARDWARE_STEPS not in output
            or "WOLFOS_QEMU_IOMMU_REVOKE_OK domain=1 publish_iotlb=1 revoke_iotlb=1 target_released=1 bme=0 te=0" not in output
            or "WOLFOS_QEMU_IOMMU_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0 te=0" not in output
            or not validate_stale_fault(output)
            or not validate_shutdown(output)
            or "bme_disabled=1 te_disabled=1" not in output
            or "WOLFOS_QEMU_IOMMU_TIMEOUT_RECOVERY_OK injected=zero_budget te=0 bme=0" not in output
            or "iommu_enabled=1" in output
            or "WOLFOS_QEMU_IOMMU_FAIL" in output
            or result.returncode != 33
        ):
            print(f"FAIL: no complete VT-d/EDU isolation proof; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1

    print("PASS: QEMU ACPI DMAR, VT-d root/context, authorized EDU copy, domain IOTLB revocation, "
          "hardware stale-translation rejection, plus an EDU DMA fault record; EDU bus mastering "
          "and translation restored off; the unit owner's shutdown proof revoked its root token.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
