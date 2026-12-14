#!/usr/bin/env python3
"""Boot the smoke ISO on q35 with two PCIe root ports and check the
read-only port report (ADR-0130).

QEMU 8.2.2 (hw/pci/pcie.c pcie_acs_init/pcie_acs_reset, saved under
refs/qemu-v8.2.2/) gives a root port an ACS capability with SV, TB,
RR, CR, UF and DT supported and every control cleared at reset; the
`disable-acs=on` port has no ACS capability at all. WolfOS never
enables ACS, so the honest result is that both ports fail the
group-audit hop check: one for controls that are off, one for having
no ACS. This proves the ECAM read path and the policy inputs against
QEMU's emulation, not isolation on any physical machine.

One EDU device sits behind each port (ADR-0132), and the kernel's own
configuration reader runs the group audit's path check for each: the
first must refuse for exactly the missing controls, the second for
having no ACS. Neither may be called isolating, and nothing is
authorized for DMA.
"""
from __future__ import annotations
import pathlib
import re
import subprocess
import sys
import tempfile

from qemu_iommu_smoke import validate_ecam_probe, validate_mcfg_ownership

ACS_REQUIRED = 0x01 | 0x04 | 0x08 | 0x10
PORT_WITH_ACS = re.compile(
    r"WOLFOS_PCIE_PORT bdf=00:10\.0 buses=(\d+)-(\d+) role=RootPort"
    r" acs_cap=0x([0-9a-f]{4}) acs_ctrl=0x([0-9a-f]{4}) missing=0x([0-9a-f]{4}) readonly=1"
)
PORT_WITHOUT_ACS = re.compile(
    r"WOLFOS_PCIE_PORT bdf=00:11\.0 buses=(\d+)-(\d+) role=RootPort acs=NoAcs readonly=1"
)
SUMMARY = "WOLFOS_PCIE_PORTS bridges=2 reported=2 acs_written=0"
PATHS = "WOLFOS_PCIE_PATHS endpoints=2 reported=2 isolating=0 windows_complete=1 dma=0"


def _buses_ok(match: re.Match[str]) -> bool:
    secondary, subordinate = int(match.group(1)), int(match.group(2))
    return 1 <= secondary <= subordinate <= 255


def validate_ports(output: str) -> bool:
    lines = output.splitlines()
    ports = [line for line in lines if line.startswith("WOLFOS_PCIE_PORT ")]
    if len(ports) != 2 or lines.count(SUMMARY) != 1:
        return False
    if any(line.startswith("WOLFOS_PCIE_PORT_ERROR") or
           (line.startswith("WOLFOS_PCIE_PORTS ") and line != SUMMARY) for line in lines):
        return False
    with_acs = [m for m in map(PORT_WITH_ACS.fullmatch, ports) if m]
    without_acs = [m for m in map(PORT_WITHOUT_ACS.fullmatch, ports) if m]
    if len(with_acs) != 1 or len(without_acs) != 1:
        return False
    port = with_acs[0]
    capability, control, missing = (int(port.group(i), 16) for i in (3, 4, 5))
    # Supported but not enabled: exactly the required set is missing,
    # and the reported value agrees with capability and control.
    return (_buses_ok(port) and _buses_ok(without_acs[0])
            and capability & ACS_REQUIRED == ACS_REQUIRED and control == 0
            and missing == ACS_REQUIRED & ~(capability & control) == ACS_REQUIRED
            and int(port.group(1)) != int(without_acs[0].group(1)))


def validate_paths(output: str) -> bool:
    """Each EDU, on its port's secondary bus, is refused by the path
    check for the reason its own port gives, and nothing else is."""
    lines = output.splitlines()
    ports = [line for line in lines if line.startswith("WOLFOS_PCIE_PORT ")]
    with_acs = [m for m in map(PORT_WITH_ACS.fullmatch, ports) if m]
    without_acs = [m for m in map(PORT_WITHOUT_ACS.fullmatch, ports) if m]
    if len(with_acs) != 1 or len(without_acs) != 1:
        return False
    expected = {
        f"WOLFOS_PCIE_PATH bdf={int(with_acs[0].group(1)):02x}:00.0 result=refused"
        f" reason=AcsControlsMissing missing=0x{ACS_REQUIRED:04x} dma=0",
        f"WOLFOS_PCIE_PATH bdf={int(without_acs[0].group(1)):02x}:00.0 result=refused"
        " reason=NoAcs dma=0",
    }
    paths = [line for line in lines if line.startswith("WOLFOS_PCIE_PATH ")]
    summaries = [line for line in lines if line.startswith("WOLFOS_PCIE_PATHS ")]
    return (len(paths) == 2 and set(paths) == expected and summaries == [PATHS]
            and not any(line.startswith("WOLFOS_PCIE_PATH_ERROR") for line in lines))


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pcie_acs_smoke.py path/to/wolfos-smoke.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-pcie-acs-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-vga", "std",
            "-device", "pcie-root-port,id=rp0,chassis=1,slot=1,addr=0x10",
            "-device", "pcie-root-port,id=rp1,chassis=2,slot=2,addr=0x11,disable-acs=on",
            "-device", "edu,bus=rp0,addr=0",
            "-device", "edu,bus=rp1,addr=0",
            "-cdrom", str(iso), "-boot", "d",
            "-serial", f"file:{log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=45, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: QEMU did not reach smoke-exit in 45 seconds")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 2
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        checks = {
            "boot": "WOLFOS_BOOT_OK" in output,
            "ecam_probe": validate_ecam_probe(output),
            "mcfg_ownership": validate_mcfg_ownership(output, 0),
            "ports": validate_ports(output),
            "paths": validate_paths(output),
            "exit": run.returncode == 33,
        }
        failed = [name for name, ok in checks.items() if not ok]
        if failed:
            print(f"FAIL: {failed}")
            print(run.stderr.decode(errors="replace"))
            return 1
        print("PASS: ECAM port report matches QEMU's root-port ACS emulation (no ACS written);"
              " the kernel path check refuses both bridged EDUs for their ports' reasons")
        return 0


if __name__ == "__main__":
    sys.exit(main())
