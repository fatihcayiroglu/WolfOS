#!/usr/bin/env python3
"""Require an HPET comparator, found through the ACPI HPET table, to send
its interrupt as an FSB (MSI) message to the AP chosen for it, never before
its deadline; to be moved to another AP while armed without the old AP
seeing it; and to run periodically on one AP until it is stopped.

The kernel borrows one FSB-capable comparator (QEMU needs `hpet.msi=on`),
aims it at vector 0x61 on each AP in turn for a one-shot deadline, moves an
armed deadline from the first AP to the last, then runs it periodically on
the second AP. Each handler reads the HPET main counter on arrival. The BSP
keeps IF=0 with its local APIC enabled, so a misrouted message would stay
requested there. Runs at 3 and 4 vCPUs (two and three APs).
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

VECTOR = 0x61
TICKS = 8
# The kernel logs at most this many messages in all.
LOG_SLOTS = 512
LATE_LIMIT_US = 200_000
MAX_PERIOD_FS = 100_000_000
ACPI = re.compile(
    r"(?m)^WOLFOS_HPET_ACPI_OK base=(0x[0-9a-f]+) block_id=(0x[0-9a-f]{8}) "
    r"comparators=([0-9]+) vendor=(0x[0-9a-f]{4}) sequence=([0-9]+) "
    r"min_tick=([0-9]+)\r?$"
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_HPET_AP_TIMER_BEGIN base=(0x[0-9a-f]+) timer=([0-9]+) "
    r"comparators=([0-9]+) period_fs=([0-9]+) counter_was_running=([01]) "
    r"vector=0x61 cpus=([0-9]+) aps=([0-9]+) one_shot_us=2000 "
    r"retarget_us=200000 period_us=1000 ticks=8\r?$"
)
CPU = re.compile(
    r"(?m)^WOLFOS_HPET_AP_TIMER_CPU index=([0-9]+) apic=([0-9]+) "
    r"messages=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_HPET_AP_TIMER_OK base=(0x[0-9a-f]+) timer=([0-9]+) "
    r"period_fs=([0-9]+) cpus=([0-9]+) aps=([0-9]+) vector=0x61 "
    r"one_shot=([0-9]+) one_shot_max_late_us=([0-9]+) "
    r"retarget_from=([0-9]+) retarget_to=([0-9]+) retarget_stale=0 "
    r"periodic_cpu=([0-9]+) periodic_ticks=([0-9]+) periodic_early=0 "
    r"after_stop=0 messages=([0-9]+) eoi=([0-9]+) early=0 wrong_cpu=0 "
    r"unknown_cpu=0 bad_counter_read=0 spurious=0 unexpected_ipi=0 bsp_if=0 "
    r"bsp_lapic_idle=1 ap_lapic_idle=1 restored=1 mapping_kept=1\r?$"
)
SMP = re.compile(r"(?m)^WOLFOS_SMP_APS_OK total=([0-9]+) bsp_lapic=0 ap_acks=([0-9]+)\r?$")
FORBIDDEN = (
    "WOLFOS_HPET_AP_TIMER_ERROR",
    "WOLFOS_HPET_AP_TIMER_TEST_FAILED",
    "WOLFOS_AP_IPI_ERROR",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_ACPI_TOPOLOGY_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def only(pattern: re.Pattern, output: str, name: str):
    found = list(pattern.finditer(output))
    if len(found) != 1:
        return None, f"{len(found)} {name} lines, want exactly one"
    return found[0], None


def expected_messages(aps: int, ticks: int) -> dict[int, int]:
    """Messages each AP must take. On QEMU q35 AP n has index and ID n:
    one one-shot each, the retarget on the last AP, the periodic run on
    the second."""
    counts = {index: 1 for index in range(1, aps + 1)}
    counts[aps] += 1
    counts[2] += ticks
    return counts


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine HPET AP timer proof, or None."""
    aps = cpus - 1
    if aps < 2:
        return "the HPET AP timer proof needs at least two APs"
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    acpi, problem = only(ACPI, output, "HPET ACPI")
    if problem:
        return problem
    begin, problem = only(BEGIN, output, "BEGIN")
    if problem:
        return problem
    ok, problem = only(OK, output, "OK")
    if problem:
        return problem
    smp, problem = only(SMP, output, "SMP")
    if problem:
        return problem
    if (int(smp.group(1)), int(smp.group(2))) != (cpus, aps):
        return "SMP line does not match the vCPU count"
    boot = output.find("WOLFOS_BOOT_OK")
    if boot < 0:
        return "boot did not finish after the proof"

    base = int(acpi.group(1), 16)
    block_id = int(acpi.group(2), 16)
    comparators = int(acpi.group(3))
    if base == 0 or base % 4096 or base >= 1 << 52:
        return f"ACPI HPET base {base:#x} is not a mappable page"
    if int(acpi.group(4), 16) != block_id >> 16 or block_id >> 16 in (0, 0xFFFF):
        return "ACPI vendor does not match the block ID"
    if comparators != ((block_id >> 8) & 0x1F) + 1 or comparators < 3:
        return "ACPI comparator count does not match the block ID"
    if int(begin.group(1), 16) != base or int(ok.group(1), 16) != base:
        return "the proof did not use the block the ACPI table declared"
    timer = int(begin.group(2))
    if int(ok.group(2)) != timer:
        return "BEGIN and OK name different comparators"
    if not 2 <= timer < min(comparators, 24):
        return f"comparator {timer} is legacy-routable or outside the block"
    if int(begin.group(3)) != comparators:
        return "the device and the ACPI table disagree on the comparator count"
    period_fs = int(begin.group(4))
    if not 0 < period_fs <= MAX_PERIOD_FS or int(ok.group(3)) != period_fs:
        return f"counter period {period_fs} fs is invalid or inconsistent"
    if (int(begin.group(6)), int(begin.group(7))) != (cpus, aps):
        return "BEGIN does not match the vCPU count"
    if (int(ok.group(4)), int(ok.group(5))) != (cpus, aps):
        return "OK does not match the vCPU count"

    if int(ok.group(6)) != aps:
        return f"{ok.group(6)} one-shot deadlines, want one per AP ({aps})"
    if int(ok.group(7)) > LATE_LIMIT_US:
        return "a one-shot message arrived later than the limit"
    if (int(ok.group(8)), int(ok.group(9))) != (1, aps):
        return "the retarget did not move from the first AP to the last"
    if int(ok.group(10)) != 2:
        return "the periodic run was not on the second AP"
    ticks = int(ok.group(11))
    if ticks < TICKS:
        return f"{ticks} periodic messages, want at least {TICKS}"
    if ticks > LOG_SLOTS - aps - 1:
        return f"{ticks} periodic messages, more than the kernel can log"
    messages, eoi = int(ok.group(12)), int(ok.group(13))
    want = expected_messages(aps, ticks)
    if messages != sum(want.values()) or eoi != messages:
        return f"{messages} messages and {eoi} EOIs, want {sum(want.values())} each"

    lines = list(CPU.finditer(output))
    if len(lines) != aps:
        return f"{len(lines)} per-AP lines, want {aps}"
    seen = set()
    for line in lines:
        index, apic, count = (int(value) for value in line.groups())
        if index in seen or index not in want:
            return f"unexpected or repeated AP line index={index}"
        seen.add(index)
        if apic != index:
            return f"AP {index} reports xAPIC ID {apic}"
        if count != want[index]:
            return f"AP {index} took {count} messages, want {want[index]}"

    order = [acpi.start(), smp.start(), begin.start(),
             min(line.start() for line in lines), ok.start(), boot]
    if order != sorted(order) or max(line.start() for line in lines) > ok.start():
        return "markers are out of order"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-hpet-ap-timer-") as tmp:
        serial = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-smp", str(cpus), "-global", "hpet.msi=on",
            "-vga", "std", "-cdrom", str(iso.resolve()),
            "-boot", "d", "-serial", f"file:{serial}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except subprocess.TimeoutExpired:
            print(f"FAIL: HPET AP timer smoke timed out at {cpus} vCPUs")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output, cpus)
        if problem is None and run.returncode != 33:
            problem = f"QEMU exit {run.returncode}, expected 33"
        if problem is not None:
            print(f"FAIL ({cpus} vCPUs): {problem}")
            print(run.stderr.decode(errors="replace"))
            return False
        print(
            f"PASS ({cpus} vCPUs): the ACPI-declared HPET comparator reached each "
            "chosen AP once, never early, moved while armed, and ran periodically"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: hpet_ap_timer_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
