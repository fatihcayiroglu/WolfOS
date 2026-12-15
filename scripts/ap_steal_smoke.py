#!/usr/bin/env python3
"""Require idle APs to take queued work from a busy AP, every job to run
exactly once, and the owner and every thief to do part of the work.

AP 1 owns a bounded work-stealing deque: it creates all jobs, pushes them,
and runs some itself. Every other AP is a thief that starts with no work
and steals the oldest queued job when idle. All CPUs keep IF=0; the BSP
creates and runs nothing and only checks the result. Runs at 3, 4 and 5
vCPUs (one, two and three thieves).
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

OWNER = 1
JOBS = 192
CAPACITY = 64
PUSHES_PER_POP = 4
BSP = 0
BEGIN = re.compile(
    r"(?m)^WOLFOS_AP_STEAL_BEGIN cpus=([0-9]+) aps=([0-9]+) owner=1 "
    r"thieves=([0-9]+) jobs=192 capacity=64 pushes_per_pop=4\r?$"
)
CPU = re.compile(
    r"(?m)^WOLFOS_AP_STEAL_CPU index=([0-9]+) apic=([0-9]+) "
    r"role=(owner|thief) executed=([0-9]+) steals=([0-9]+) retries=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_AP_STEAL_OK cpus=([0-9]+) aps=([0-9]+) owner=1 "
    r"thieves=([0-9]+) jobs=192 capacity=64 executed=([0-9]+) "
    r"owner_ran=([0-9]+) stolen=([0-9]+) exactly_once=([0-9]+) "
    r"results_ok=([0-9]+) full_pushes=([0-9]+) retries=([0-9]+) "
    r"wrong_cpu_refused=([0-9]+) deque_empty=1 bsp_ran=0 bsp_if=0 "
    r"unexpected_ipi=0 spurious=0\r?$"
)
FORBIDDEN = (
    "WOLFOS_AP_STEAL_ERROR",
    "WOLFOS_AP_STEAL_TEST_FAILED",
    "WOLFOS_AP_IPI_ERROR",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine work-stealing proof, or None."""
    aps = cpus - 1
    thieves = aps - 1
    if thieves < 1:
        return "the work-stealing proof needs an owner AP and at least one thief"
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("begin", BEGIN, "WOLFOS_AP_STEAL_BEGIN"),
        ("ok", OK, "WOLFOS_AP_STEAL_OK"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    lines = list(CPU.finditer(output))
    if output.count("WOLFOS_AP_STEAL_CPU") != len(lines) or len(lines) != aps:
        return f"expected exactly {aps} well-formed per-AP lines"
    smp_marker = f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic={BSP} "
    if output.count("WOLFOS_SMP_APS_OK") != 1 or output.count(smp_marker) != 1:
        return f"expected exactly one AP boot line for {cpus} CPUs with BSP {BSP}"
    begin = BEGIN.search(output)
    ok = OK.search(output)
    boot = output.find("WOLFOS_BOOT_OK")
    order = [output.find(smp_marker), begin.start()] + [line.start() for line in lines]
    order += [ok.start(), boot]
    if boot < 0 or order != sorted(order):
        return "evidence lines are missing or out of order"
    if tuple(map(int, begin.groups())) != (cpus, aps, thieves):
        return f"proof ran with {begin.group(1)} CPUs, QEMU had {cpus}"

    total = 0
    stolen = 0
    retries = 0
    owner_ran = None
    for position, line in enumerate(lines):
        index, apic, role, executed, steals, retry = line.groups()
        index, apic, executed, steals, retry = map(int, (index, apic, executed, steals, retry))
        if index != position + 1 or index == BSP:
            return f"per-AP line {position} names CPU {index}"
        # On QEMU q35, CPU n has xAPIC ID n.
        if apic != index:
            return f"CPU {index} reports xAPIC ID {apic}"
        if index == OWNER:
            if role != "owner" or steals != 0 or executed < 1:
                return f"owner line is not an owner that ran its own work: {line.group(0)}"
            owner_ran = executed
        else:
            if role != "thief":
                return f"CPU {index} is not a thief"
            if steals < 1 or executed != steals:
                return f"thief {index} ran {executed} jobs from {steals} steals"
        total += executed
        stolen += steals
        retries += retry

    values = list(map(int, ok.groups()))
    (ok_cpus, ok_aps, ok_thieves, executed, ok_owner, ok_stolen, once,
     results, full, ok_retries, refused) = values
    if (ok_cpus, ok_aps, ok_thieves) != (cpus, aps, thieves):
        return "summary CPU counts do not match the run"
    if total != JOBS or executed != JOBS or once != JOBS or results != JOBS:
        return f"executed={executed} exactly_once={once} results_ok={results}, want {JOBS}"
    if ok_owner != owner_ran or ok_stolen != stolen or ok_owner + ok_stolen != JOBS:
        return "summary owner/stolen counts do not match the per-AP lines"
    if ok_retries != retries:
        return "summary retries do not match the per-AP lines"
    if refused != 2 + 2 * thieves:
        return f"{refused} wrong-CPU pushes/pops refused, want {2 + 2 * thieves}"
    if full > JOBS:
        return f"{full} full pushes for {JOBS} jobs"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-steal-") as tmp:
        serial = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-smp", str(cpus), "-vga", "std", "-cdrom", str(iso.resolve()),
            "-boot", "d", "-serial", f"file:{serial}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except subprocess.TimeoutExpired:
            print(f"FAIL: work-stealing smoke timed out at {cpus} vCPUs")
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
            f"PASS ({cpus} vCPUs): {cpus - 2} idle AP(s) stole work from AP 1; "
            f"all {JOBS} jobs ran exactly once with correct results"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_steal_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, cpus) for cpus in (3, 4, 5)]) else 1


if __name__ == "__main__":
    sys.exit(main())
