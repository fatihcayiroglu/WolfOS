#!/usr/bin/env python3
"""The AMD-Vi driver proof's evidence, shared by the NVMe and AHCI validators
(ADR-0399).

The EDU revocation proof runs first and must leave the unit shut down. The
driver proof then claims the same unit again, builds a device table that
translates the one controller only, and publishes each of the driver's frames
at its own I/O virtual address above 256 GiB, with the least access its role
needs, through a sealed whole-domain invalidation each. The whole driver proof
runs on those addresses with nothing in the unit's event log. On the live
controller the kernel then aims a read at the physical address of a canary
frame the domain does not map, and at the address of a buffer it has just
revoked: neither frame may change. QEMU 8.2.2 drops such a write without an
event record and the controller reports success, so the evidence is the
untouched memory; any event the unit does log must name the controller and
the probed page. Everything is detached, shut down and returned.
"""
import re
import subprocess
from pathlib import Path
from typing import Callable

PAGE = 4096
RAM_BYTES = 512 << 20
IOVA_BASE = 0x40_0000_0000

COMMON_FORBIDDEN = (
    "WOLFOS_QEMU_AMDVI_FAIL",
    "WOLFOS_QEMU_IOMMU_FAIL",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_ACPI_TOPOLOGY_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
EDU_DONE = "WOLFOS_QEMU_AMDVI_MMIO_OK "
EDU_SHUTDOWN = re.compile(
    r"(?m)^WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED base=(0x[0-9a-f]+) tokens_revoked=1 live_frames=0\r?$"
)
DEFAULT_DENY = re.compile(
    r"(?m)^WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=([0-9]+) blocked=([0-9]+) installed=1 untranslated=0\r?$"
)
INVALIDATED = re.compile(
    r"(?m)^WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=(driver_publish|driver_revoke) domain=1 "
    r"sealed=1 recorded=1\r?$"
)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


class Driver:
    """What differs between the NVMe and AHCI flavors."""

    def __init__(self, tag: str, name: str, frames: int, revoked: int,
                 line: re.Pattern, check_line: Callable[[re.Match], str | None]):
        self.tag, self.name, self.frames, self.revoked = tag, name, frames, revoked
        self.line, self.check_line = line, check_line
        self.forbidden = (
            f"WOLFOS_{tag}_AMDVI_ERROR",
            f"WOLFOS_{tag}_AMDVI_FRAMES_KEPT",
            f"WOLFOS_{tag}_AMDVI_TEST_FAILED",
        ) + COMMON_FORBIDDEN
        self.begin = re.compile(
            rf"(?m)^WOLFOS_{tag}_AMDVI_BEGIN bdf=00:([0-9a-f]{{2}})\.([0-7]) unit=(0x[0-9a-f]+) "
            r"efr=(0x[0-9a-f]+) control=0x0 status=0x0 idle=1 iova_base=(0x[0-9a-f]+) "
            r"other_bus_masters_stopped=([0-9]+)\r?$"
        )
        self.unit = re.compile(
            rf"(?m)^WOLFOS_{tag}_AMDVI_UNIT base=(0x[0-9a-f]+) device_table=(0x[0-9a-f]+) "
            r"root=(0x[0-9a-f]+) domain=1 reclaimed=1 enabled=1\r?$"
        )
        self.interrupt_block = re.compile(
            r"(?m)^WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=(0x[0-9a-f]+) len_field=9 entries=512 "
            r"zeroed=1 covered=([0-9]+) blocking=([0-9]+) own=0 untranslated=([0-9]+) "
            rf"{name}_on_blocking=1 before_enable=1\r?$"
        )
        self.ok = re.compile(
            rf"(?m)^WOLFOS_{tag}_AMDVI_OK bdf=00:([0-9a-f]{{2}})\.([0-7]) unit=(0x[0-9a-f]+) domain=1 "
            r"canary=(0x[0-9a-f]+) bypass_status=(0x[0-9a-f]+) bypass_events=([0-9]+) canary_intact=1 "
            r"read_after_bypass=1 revoked_iova=(0x[0-9a-f]+) revoke_status=(0x[0-9a-f]+) "
            r"revoke_events=([0-9]+) revoked_frame_intact=1 sealed_publishes=([0-9]+) "
            r"sealed_revocations=([0-9]+) detached=1 id_released=1 unit_shutdown_verified=1 "
            r"bus_master_left=0 frames_returned=1 unmapped=1\r?$"
        )


def check_evidence(driver: Driver, output: str) -> str | None:
    for marker in driver.forbidden:
        if marker in output:
            return f"forbidden marker {marker}"
    edu = output.find(EDU_DONE)
    if edu < 0:
        return "the EDU revocation proof did not finish"
    shutdown, problem = one(EDU_SHUTDOWN, output, "EDU SHUTDOWN_VERIFIED")
    if problem:
        return problem
    begin, problem = one(driver.begin, output, "BEGIN")
    if problem:
        return problem
    unit, problem = one(driver.unit, output, "UNIT")
    if problem:
        return problem
    line, problem = one(driver.line, output, "DRIVER_OK")
    if problem:
        return problem
    ok, problem = one(driver.ok, output, "OK")
    if problem:
        return problem
    if not shutdown.start() < edu < begin.start() < unit.start() < line.start() < ok.start():
        return f"the {driver.name} proof must follow the EDU proof's verified shutdown, in order"
    base = shutdown.group(1)
    if (begin.group(3), unit.group(1), ok.group(3)) != (base, base, base):
        return f"the {driver.name} proof must claim the unit the EDU proof shut down"
    if begin.group(1, 2) != ok.group(1, 2):
        return "BEGIN and OK name different functions"
    if int(begin.group(5), 16) != IOVA_BASE:
        return f"I/O addresses start at {begin.group(5)}, want {IOVA_BASE:#x}"

    # The driver's device table: one translated entry, every other covered
    # id blocked, interrupts of all but the I/O APIC on the zero table.
    window = output[begin.end():unit.start()]
    deny = list(DEFAULT_DENY.finditer(window))
    block = list(driver.interrupt_block.finditer(window))
    if len(deny) != 1 or len(block) != 1:
        return "the device table must be audited once before the unit is enabled"
    covered, blocked = int(deny[0].group(1)), int(deny[0].group(2))
    if blocked != covered - 1:
        return "every covered device id but the controller must be blocked"
    if int(block[0].group(2)) != covered or int(block[0].group(3)) + int(block[0].group(4)) != covered:
        return "every covered entry must block interrupts or be an IVRS I/O APIC"

    sealed = [match.group(1) for match in INVALIDATED.finditer(output[unit.end():ok.start()])]
    frames = driver.frames
    if sealed != ["driver_publish"] * frames + ["driver_revoke"] * frames:
        return "each frame needs one sealed publish before I/O and one sealed revocation"
    publishes, revocations = int(ok.group(10)), int(ok.group(11))
    if (publishes, revocations) != (frames, frames):
        return f"{publishes} publishes and {revocations} revocations, want {frames} of each"

    problem = driver.check_line(line)
    if problem:
        return problem
    canary = int(ok.group(4), 16)
    if not 0 < canary < RAM_BYTES or canary % PAGE:
        return f"canary {canary:#x} is not a page of the guest's RAM"
    if int(ok.group(7), 16) != IOVA_BASE + driver.revoked * PAGE:
        return f"revoked address {ok.group(7)}, want {IOVA_BASE + driver.revoked * PAGE:#x}"

    if output.find("WOLFOS_BOOT_OK") < ok.end():
        return "WOLFOS_BOOT_OK missing after the proof"
    return None


def boot(iso: Path, serial: Path, disk_args: list[str]) -> subprocess.CompletedProcess | str:
    """Boot the flavor with QEMU's AMD IOMMU, its EDU device and the disk."""
    cmd = [
        "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
        "-vga", "std",
        # The remapping unit must exist before the devices it translates.
        "-device", "amd-iommu,intremap=on",
        "-device", "edu",
        "-cdrom", str(iso.resolve()), "-boot", "d",
        "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
    ] + disk_args
    try:
        return subprocess.run(cmd, capture_output=True, timeout=120, check=False)
    except subprocess.TimeoutExpired:
        return "timed out"
    except FileNotFoundError:
        return "qemu-system-x86_64 missing"
