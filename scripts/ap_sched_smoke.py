#!/usr/bin/env python3
"""Require a preemptive SMP scheduler with work stealing on real (emulated) APs.

Six kernel tasks never yield. Every AP runs its own oldest queued task
under a one-shot local APIC timer; the timer captures the task's frame and
x87/SSE image and hands the task back to the scheduler, which queues it on
that AP. An AP with an empty queue steals the oldest task queued on another
AP and resumes the captured frame there. AP 1 admits the tasks and runs one
slice of each first, so every steal moves a preempted context. The BSP runs
no task. Task 0 blocks across five timer interrupts on the seeder, wakes on
AP 2 and resumes on a different AP from the one that blocked it. Runs at 3,
4 and 5 vCPUs (one, two and three thieves).
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

SEEDER = 1
WAKER = 2
PARK_TASK = 0
TASKS = 6
SLICES = 6
TOTAL = TASKS * SLICES
BSP = 0
BEGIN = re.compile(
    r"(?m)^WOLFOS_AP_SCHED_BEGIN cpus=([0-9]+) aps=([0-9]+) seeder=1 "
    r"thieves=([0-9]+) tasks=6 slices=6 vector=0xe4\r?$"
)
TASK = re.compile(
    r"(?m)^WOLFOS_AP_SCHED_TASK index=([0-9]+) slices=([0-9]+) preempts=([0-9]+) "
    r"cpus=0x([0-9a-f]+) hops=([0-9]+) steps=([0-9]+) digest_ok=([01]) canary=([01])\r?$"
)
CPU = re.compile(
    r"(?m)^WOLFOS_AP_SCHED_CPU index=([0-9]+) apic=([0-9]+) role=(seeder|thief) "
    r"slices=([0-9]+) timer_irqs=([0-9]+) steals=([0-9]+) migrations=([0-9]+) "
    r"empty=([0-9]+)\r?$"
)
WAKE = re.compile(
    r"(?m)^WOLFOS_AP_SCHED_WAKE task=([0-9]+) blocked_after=([0-9]+) blocked_cpu=([0-9]+) "
    r"wake_cpu=([0-9]+) resume_cpu=([0-9]+) parked_timer_irqs=([0-9]+) "
    r"frozen_steps=([0-9]+) final_steps=([0-9]+)\r?$"
)
STALE = re.compile(r"(?m)^WOLFOS_AP_SCHED_STALE rejected=([0-9]+)\r?$")
OK = re.compile(
    r"(?m)^WOLFOS_AP_SCHED_OK cpus=([0-9]+) aps=([0-9]+) thieves=([0-9]+) tasks=6 "
    r"slices=([0-9]+) timer_irqs=([0-9]+) steals=([0-9]+) migrations=([0-9]+) "
    r"task_hops=([0-9]+) tasks_moved=([0-9]+) empty_slices=([0-9]+) pushes=([0-9]+) "
    r"tasks_ok=([0-9]+) owner_conflicts=0 xmm_bad=0 cookie_bad=0 queues_empty=1 "
    r"bsp_ran=0 bsp_if=0 unexpected_ipi=0 spurious=0\r?$"
)
FORBIDDEN = (
    "WOLFOS_AP_SCHED_ERROR",
    "WOLFOS_AP_SCHED_TEST_FAILED",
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
    """Return why the serial log is not a genuine scheduler proof, or None."""
    aps = cpus - 1
    thieves = aps - 1
    if thieves < 1:
        return "the scheduler proof needs a seeding AP and at least one thief"
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("begin", BEGIN, "WOLFOS_AP_SCHED_BEGIN"),
        ("wake", WAKE, "WOLFOS_AP_SCHED_WAKE"),
        ("stale", STALE, "WOLFOS_AP_SCHED_STALE"),
        ("ok", OK, "WOLFOS_AP_SCHED_OK"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    tasks = list(TASK.finditer(output))
    if output.count("WOLFOS_AP_SCHED_TASK") != len(tasks) or len(tasks) != TASKS:
        return f"expected exactly {TASKS} well-formed task lines"
    lines = list(CPU.finditer(output))
    if output.count("WOLFOS_AP_SCHED_CPU") != len(lines) or len(lines) != aps:
        return f"expected exactly {aps} well-formed per-AP lines"
    smp_marker = f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic={BSP} "
    if output.count("WOLFOS_SMP_APS_OK") != 1 or output.count(smp_marker) != 1:
        return f"expected exactly one AP boot line for {cpus} CPUs with BSP {BSP}"
    begin = BEGIN.search(output)
    wake = WAKE.search(output)
    stale = STALE.search(output)
    ok = OK.search(output)
    boot = output.find("WOLFOS_BOOT_OK")
    order = [output.find(smp_marker), begin.start()]
    order += [line.start() for line in tasks] + [line.start() for line in lines]
    order += [wake.start(), stale.start(), ok.start(), boot]
    if boot < 0 or order != sorted(order):
        return "evidence lines are missing or out of order"
    if int(stale.group(1)) != TOTAL - TASKS:
        return "not every resumed slice rejected the earlier dispatch claim"
    if tuple(map(int, begin.groups())) != (cpus, aps, thieves):
        return f"proof ran with {begin.group(1)} CPUs, QEMU had {cpus}"

    ap_mask = ((1 << cpus) - 1) & ~1
    hops_total = 0
    moved = 0
    for position, line in enumerate(tasks):
        index, slices, preempts, mask, hops, steps, digest_ok, canary = line.groups()
        index, slices, preempts, hops, steps = map(int, (index, slices, preempts, hops, steps))
        mask = int(mask, 16)
        if index != position:
            return f"task line {position} names task {index}"
        if slices != SLICES or preempts != SLICES:
            return f"task {index} ran {slices} slices with {preempts} timer preemptions, want {SLICES}"
        if digest_ok != "1" or canary != "1" or steps < 1:
            return f"task {index} lost its state: {line.group(0)}"
        if mask == 0 or mask & ~ap_mask:
            return f"task {index} ran on CPUs {mask:#x}, outside the APs {ap_mask:#x}"
        if hops < bin(mask).count("1") - 1:
            return f"task {index} ran on {bin(mask).count('1')} CPUs with only {hops} moves"
        hops_total += hops
        moved += int(bin(mask).count("1") > 1)

    (task, blocked_after, blocked_cpu, wake_cpu, resume_cpu,
     parked_irqs, frozen_steps, final_steps) = map(int, wake.groups())
    if (task, blocked_after, blocked_cpu, wake_cpu) != (PARK_TASK, 1, SEEDER, WAKER):
        return "wake does not identify task 0's first seeder slice and the waking AP"
    paused = tasks[task].groups()
    task_mask = int(paused[3], 16)
    if not WAKER <= resume_cpu < cpus or task_mask & (1 << resume_cpu) == 0:
        return "the parked task did not resume on another AP recorded in its task line"
    if parked_irqs != TASKS - 1 or final_steps != int(paused[5]) or final_steps <= frozen_steps:
        return "the parked task lacks the required elapsed timer IRQs or post-wake progress"

    slices_total = 0
    irqs_total = 0
    steals_total = 0
    migrations_total = 0
    empty_total = 0
    for position, line in enumerate(lines):
        index, apic, role, slices, irqs, steals, migrations, empty = line.groups()
        index, apic, slices, irqs, steals, migrations, empty = map(
            int, (index, apic, slices, irqs, steals, migrations, empty))
        if index != position + 1 or index == BSP:
            return f"per-AP line {position} names CPU {index}"
        # On QEMU q35, CPU n has xAPIC ID n.
        if apic != index:
            return f"CPU {index} reports xAPIC ID {apic}"
        if role != ("seeder" if index == SEEDER else "thief"):
            return f"CPU {index} has role {role}"
        if slices < 1 or irqs != slices:
            return f"CPU {index} ran {slices} slices with {irqs} timer interrupts"
        if index == SEEDER and slices < TASKS:
            return f"the seeder ran {slices} slices, fewer than its {TASKS} seeding slices"
        if index != SEEDER and (steals < 1 or migrations < 1):
            return f"thief {index} never moved a preempted task: {line.group(0)}"
        if empty > slices or migrations > slices or steals > slices:
            return f"CPU {index} counts exceed its slices: {line.group(0)}"
        slices_total += slices
        irqs_total += irqs
        steals_total += steals
        migrations_total += migrations
        empty_total += empty

    values = list(map(int, ok.groups()))
    (ok_cpus, ok_aps, ok_thieves, ok_slices, ok_irqs, ok_steals, ok_migrations,
     ok_hops, ok_moved, ok_empty, pushes, tasks_ok) = values
    if (ok_cpus, ok_aps, ok_thieves) != (cpus, aps, thieves):
        return "summary CPU counts do not match the run"
    if slices_total != TOTAL or ok_slices != TOTAL or ok_irqs != TOTAL or irqs_total != TOTAL:
        return f"{ok_slices} slices and {ok_irqs} timer interrupts, want {TOTAL}"
    if (ok_steals, ok_migrations, ok_empty) != (steals_total, migrations_total, empty_total):
        return "summary steals, migrations or empty slices do not match the per-AP lines"
    if (ok_hops, ok_moved) != (hops_total, moved):
        return "summary task moves do not match the task lines"
    if migrations_total < thieves or ok_hops > migrations_total or moved < 1:
        return f"{migrations_total} migrations, {ok_hops} task moves, {moved} tasks on several CPUs"
    if pushes != TOTAL or tasks_ok != TASKS:
        return f"pushes={pushes} tasks_ok={tasks_ok}, want {TOTAL} and {TASKS}"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-sched-") as tmp:
        serial = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-smp", str(cpus), "-vga", "std", "-cdrom", str(iso.resolve()),
            "-boot", "d", "-serial", f"file:{serial}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        except subprocess.TimeoutExpired:
            print(f"FAIL: scheduler smoke timed out at {cpus} vCPUs")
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
            f"PASS ({cpus} vCPUs): {TASKS} timer-preempted tasks ran {SLICES} slices each; "
            f"{cpus - 2} idle AP(s) stole preempted tasks; task {PARK_TASK} blocked and resumed"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_sched_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, cpus) for cpus in (3, 4, 5)]) else 1


if __name__ == "__main__":
    sys.exit(main())
