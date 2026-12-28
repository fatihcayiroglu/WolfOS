#!/usr/bin/env python3
"""The desktop's programs on 1, 2, 4, 8 and 16 CPUs (ADR-0363 to ADR-0369).

Boots the normal ISO under QEMU once per CPU count given (`-cpu max`, so
the CPU reports XSAVE and AVX, or `--cpu-model` to choose another) and,
through the PS/2 keyboard over QMP only:

1. switches the shell to the US layout (`layout us`);
2. starts `spin` in the background once per AP, up to five, and `simd`
   twice: simd checks that its x87, SSE and, where enabled, AVX registers
   start in the initial state and keep its own patterns through
   preemption, system calls and moves between CPUs, and exits 3 or 4 if
   not;
3. on two CPUs or more, `taskset` moves the first simd to the BSP while it
   runs, through a recall IPI if it is on its AP at that moment, and on
   three or more pins the first spin to CPU 2;
4. `smp` prints the processor report;
5. kills every spin, then powers off.

Twice nothing runs for some seconds, before the first program and after
the last one has ended: the host then counts the CPU time of each virtual
CPU's thread, and every CPU must sleep nearly all of it (ADR-0461).

The serial log must then show: the desktop prepared every AP and each
came online; the FPU mode the CPU allows; both simd runs exiting 0; the
spins spread over distinct APs; every spin that was on an AP when it was
killed called back there by IPI first; the first simd moved from an AP to
the BSP in mid-run and still kept its registers; the pinned spin moved to
CPU 2 and ended there; every program that ran on more than one CPU had each of
them acknowledge its TLB round; and every frame returned. This is
emulator evidence only, not evidence from physical hardware.
"""
from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

from qemu_desktop_session_smoke import INPUT, Qmp, key, wait_for

TIMEOUT = 300.0
# Long enough for QEMU to send the key releases it still holds (100 ms
# each) before the last Enter goes down alone.
KEYS_DRAIN = 2.0
CPU = r"([0-9]|1[0-5])"
PREPARED = re.compile(r"WOLFOS_SMP_DESKTOP_PREPARED ok=([01]) cpus=(\d+) aps=(\d+)")
ONLINE = re.compile(rf"WOLFOS_SMP_DESKTOP_AP cpu={CPU} online=1")
FPU = re.compile(r"WOLFOS_APP_FPU mode=(off|fxsr|xsave|xsave\+avx) xcr0=0x([0-9a-f]+) bytes=(\d+)")
SPAWN = re.compile(r"WOLFOS_APP_SPAWN name=(spin|simd) pid=(\d+) frames=(\d+)")
CPU_LINE = re.compile(rf"WOLFOS_APP_CPU name=(spin|simd) pid=(\d+) cpu={CPU} ran=0x([0-9a-f]+) slices=(\d+) migrations=(\d+)")
EXIT = re.compile(r"WOLFOS_APP_EXIT name=(spin|simd) pid=(\d+) exit=(-?\d+) cpl3=1 own_cr3=1 preemptive=1 "
                  r"syscalls=(\d+) ticks=(\d+) frames_freed=(\d+) pmm_no_leak=([01])")
RECALL = re.compile(rf"WOLFOS_APP_RECALL pid=(\d+) cpu={CPU} why=(kill|grant|move|affinity)")
RECALLED = re.compile(rf"WOLFOS_APP_RECALLED pid=(\d+) cpu={CPU}")
# The slice ended another way (a timer tick, a call, a fault) just before
# the recall IPI arrived: it is still back on that AP before anything else.
CROSSED = re.compile(rf"WOLFOS_APP_RECALL_CROSSED pid=(\d+) cpu={CPU} by=(call|timer|fault|refused)")
MIGRATE = re.compile(rf"WOLFOS_APP_MIGRATE pid=(\d+) from={CPU} to={CPU}")
SHOOTDOWN = re.compile(r"WOLFOS_APP_SHOOTDOWN pid=(\d+) targets=0x([0-9a-f]+) acked=0x([0-9a-f]+)")
AFFINITY = re.compile(r"WOLFOS_APP_AFFINITY pid=(\d+) mask=0x([0-9a-f]+)")
PCID = re.compile(r"WOLFOS_APP_PCID cpuid_pcid=([01]) cpuid_invpcid=([01]) enabled=([01]) invpcid=([01])")
STALL = re.compile(rf"WOLFOS_SMP_CORE_STALL cpu={CPU} state=running")
FAULT = re.compile(rf"WOLFOS_SMP_CORE_FAULT cpu={CPU} state=(\d+) pid=(\d+)")
LEAKED = re.compile(r"WOLFOS_APP_LEAKED pid=(\d+) frames=(\d+) why=cpu_fault")
CORE = re.compile(rf"WOLFOS_SMP_CORE cpu={CPU} state=(boot|online|parked|fault) queue=(\d+) busy=(\d+) waiting=(\d+)")
STALLED = 2  # the AP the stall flavor stops (ADR-0367)
REPORT = re.compile(r"WOLFOS_SMP_REPORT moves=(\d+) recalls=(\d+) rounds=(\d+) acks=(\d+) "
                    r"tlb=(flush|pcid|pcid\+invpcid) warm=(\d+) cold=(\d+) fpu=(off|fxsr|xsave|xsave\+avx)")
# Seconds the virtual CPUs are watched with nothing to do, and before that,
# for what was running to settle.
IDLE_SECONDS = 4.0
IDLE_SETTLE = 1.5
# Most of a host CPU, in percent, that an idle virtual CPU's thread may use:
# an application core only answers a ring about every other second, the
# first core also takes the clock's 100 interrupts a second and draws the
# time. A core that spins uses about 100.
IDLE_AP_MOST = 5.0
IDLE_BSP_MOST = 25.0
# What the report shows, in percent, for an AP that runs a spin and for one
# with no program.
BUSY_LEAST = 80
FREE_MOST = 5
MAX_SPINS = 5
PIN = (1, 0x4, 2)  # pid, mask, the CPU it must end on
AMP = "shift-7"


def plan(cpus: int, stall: bool = False) -> tuple[int, bool]:
    """Spins to start, and whether one is pinned (never to the AP the
    stall test stops)."""
    return min(max(cpus - 1, 1), MAX_SPINS), cpus >= 3 and not stall


def simd_move(cpus: int, stall: bool = False) -> tuple[int, int] | None:
    """The simd moved to the BSP while it runs, and its mask."""
    return (plan(cpus)[0] + 1, 0x1) if cpus >= 2 and not stall else None


def key_bytes(name: str) -> int:
    """Bytes the PS/2 keyboard sends for one QMP send-key: a make and a
    break code for each key, the modifier's too in a chord. Every key that
    `typed` gives is one byte each way in scan code set 1."""
    parts = name.split("-") if name.startswith("shift-") else [name]
    for part in parts:
        if not (part in ("spc", "ret", "shift") or (len(part) == 1 and part.isalnum())):
            raise ValueError(f"no byte count for key {part!r}")
    return 2 * len(parts)


def check_keys(rows: list[str], sent: int) -> str:
    """Raise ValueError unless every keyboard byte sent raised its IRQ1
    and reached the desktop's queue (ADR-0373). QEMU's PS/2 controller
    drops bytes, without a word, once its 16-byte queue is full; a typed
    line that then runs wrong is input lost, never a reason to type it
    again."""
    inputs = [m for m in map(INPUT.fullmatch, rows) if m]
    if len(inputs) != 1:
        raise ValueError("expected one input count line")
    irqs, eois, dropped, lost = (int(v) for v in inputs[0].groups()[:4])
    if irqs != eois or dropped or lost:
        raise ValueError(f"keyboard counts {irqs}/{eois} dropped={dropped} lost={lost}")
    if irqs != sent:
        raise ValueError(f"the keyboard delivered {irqs} of the {sent} bytes typed")
    return f"all {sent} key bytes arrived"


def vcpu_seconds(pid: int, threads: list[int]) -> list[float]:
    """CPU time each virtual CPU's thread of QEMU `pid` has used."""
    used = []
    for tid in threads:
        # The name in parentheses may hold spaces: count from after it.
        fields = Path(f"/proc/{pid}/task/{tid}/stat").read_text().rsplit(")", 1)[1].split()
        used.append((int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK"))
    return used


def idle_shares(proc: subprocess.Popen, qmp: Qmp) -> list[float]:
    """Percent of a host CPU each virtual CPU uses while nothing runs."""
    cpus = sorted(qmp.execute("query-cpus-fast"), key=lambda cpu: cpu["cpu-index"])
    threads = [cpu["thread-id"] for cpu in cpus]
    if len(set(threads)) != len(threads):
        raise RuntimeError("QEMU runs several virtual CPUs in one thread: their use cannot be told apart")
    time.sleep(IDLE_SETTLE)
    start, before = time.monotonic(), vcpu_seconds(proc.pid, threads)
    time.sleep(IDLE_SECONDS)
    after, end = vcpu_seconds(proc.pid, threads), time.monotonic()
    return [100 * (b - a) / (end - start) for a, b in zip(before, after)]


def check_idle(windows: list[list[float]], cpus: int, stall: bool = False) -> str:
    """Raise ValueError unless every virtual CPU slept in both windows. The
    AP the stall test stops hangs with interrupts off, so it is left out of
    the second."""
    if len(windows) != 2 or any(len(shares) != cpus for shares in windows):
        raise ValueError(f"expected two idle windows of {cpus} CPUs: {windows}")
    most = [0.0, 0.0]
    for when, shares in zip(("before any program", "after the last program"), windows):
        for cpu, share in enumerate(shares):
            if stall and cpu == STALLED and shares is windows[1]:
                continue
            limit = IDLE_AP_MOST if cpu else IDLE_BSP_MOST
            if share > limit:
                raise ValueError(f"CPU {cpu} used {share:.1f}% of a host CPU with nothing to run, {when}: "
                                 f"at most {limit:.0f}%")
            most[cpu > 0] = max(most[cpu > 0], share)
    return f"idle: first CPU at most {most[0]:.1f}%" + (f", others {most[1]:.1f}%" if cpus > 1 else "")


def check_usage(rows: list[str], cpus: int) -> str:
    """Raise ValueError unless the processor report, printed while the
    spins run, counts every AP with a program as busy and every other as
    free, asleep or not: WolfMonitor shows the same counts."""
    cores = {int(m.group(1)): (m.group(2), int(m.group(3)), int(m.group(4))) for m in map(CORE.fullmatch, rows) if m}
    if any(cpu not in cores for cpu in range(cpus)):
        raise ValueError(f"the report shows CPUs {sorted(cores)} of {cpus}")
    working = 0
    for cpu in range(1, cpus):
        state, queue, busy = cores[cpu]
        if state != "online":
            continue
        if (busy < BUSY_LEAST) if queue else (busy > FREE_MOST):
            raise ValueError(f"the report shows CPU {cpu} {busy}% busy with {queue} programs")
        working += queue > 0
    return f"{working} busy APs counted as busy, the rest as free"


def typed(text: str) -> list[str]:
    """QMP key names for `text` on the US layout, then Enter."""
    names = []
    for ch in text:
        if ch == " ":
            names.append("spc")
        elif ch == "&":
            names.append(AMP)
        elif ch.isdigit() or ch.isalpha():
            names.append(ch)
        else:
            raise ValueError(f"no key for {ch!r}")
    return names + ["ret"]


@dataclass
class Run:
    name: str
    pid: int
    exit: int
    cpu: int
    ran: int
    migrations: int
    freed_all: bool


def check(rows: list[str], cpus: int, expect_fpu: str | None, stall: bool = False) -> str:
    """Raise ValueError unless the log shows what the module says. With
    `stall`, AP 2 stops answering (the desktop-ap-stall flavor): the log
    must show it called back, then taken out of use, the spin it held
    ended with its frames kept, and nothing placed on it after."""
    spins, pinned = plan(cpus, stall)
    prepared = [m for m in map(PREPARED.fullmatch, rows) if m]
    if len(prepared) != 1:
        raise ValueError("expected one PREPARED line")
    ok, seen, aps = (int(g) for g in prepared[0].groups())
    if seen != cpus or (cpus > 1 and (ok, aps) != (1, cpus - 1)) or (cpus == 1 and aps != 0):
        raise ValueError(f"PREPARED says ok={ok} cpus={seen} aps={aps} for {cpus} CPUs")
    online = sorted(int(m.group(1)) for m in map(ONLINE.fullmatch, rows) if m)
    if online != list(range(1, cpus)):
        raise ValueError(f"APs online {online}, expected 1 to {cpus - 1}")
    fpu = [m for m in map(FPU.fullmatch, rows) if m]
    if len(fpu) != 1:
        raise ValueError("expected one FPU line")
    mode = fpu[0].group(1)
    if expect_fpu is not None and mode != expect_fpu:
        raise ValueError(f"FPU mode {mode}, expected {expect_fpu}")
    # PCID: on whenever CPUID reports it; then the report says so, some
    # slices kept their entries, and INVPCID is used only if reported.
    pcid = [m for m in map(PCID.fullmatch, rows) if m]
    if len(pcid) != 1:
        raise ValueError("expected one PCID line")
    has_pcid, has_invpcid, on, invpcid = (g == "1" for g in pcid[0].groups())
    if on != has_pcid or invpcid != (on and has_invpcid):
        raise ValueError(f"PCID line {pcid[0].group(0)}")
    report = [m for m in map(REPORT.fullmatch, rows) if m]
    if len(report) != 1:
        raise ValueError("expected one SMP report line")
    tlb, warm, cold = report[0].group(5), int(report[0].group(6)), int(report[0].group(7))
    if report[0].group(8) != mode:
        raise ValueError("the report's FPU mode differs from the boot's")
    if tlb != ("pcid+invpcid" if invpcid else "pcid" if on else "flush"):
        raise ValueError(f"report says tlb={tlb}")
    if on and (warm == 0 or cold == 0):
        raise ValueError(f"PCID on, but {warm} slices kept entries and {cold} dropped them")
    if not on and warm + cold:
        raise ValueError("PCID off, yet slices were counted")

    cpu_lines = {int(m.group(2)): m for m in map(CPU_LINE.fullmatch, rows) if m}
    runs: dict[int, Run] = {}
    for m in map(EXIT.fullmatch, rows):
        if not m:
            continue
        pid = int(m.group(2))
        c = cpu_lines.get(pid)
        if c is None or c.group(1) != m.group(1):
            raise ValueError(f"pid {pid} exited without its CPU line")
        runs[pid] = Run(m.group(1), pid, int(m.group(3)), int(c.group(3)), int(c.group(4), 16),
                        int(c.group(6)), m.group(7) == "1")
    spawned = [(m.group(1), int(m.group(2))) for m in map(SPAWN.fullmatch, rows) if m]
    want = [("spin", pid) for pid in range(1, spins + 1)] + [("simd", spins + 1), ("simd", spins + 2)]
    if spawned != want:
        raise ValueError(f"spawned {spawned}, expected {want}")
    stranded = None
    if stall:
        stalls = [int(m.group(1)) for m in map(STALL.fullmatch, rows) if m]
        faults = [(int(m.group(1)), int(m.group(2)), int(m.group(3))) for m in map(FAULT.fullmatch, rows) if m]
        if stalls != [STALLED] or len(faults) != 1 or faults[0][0] != STALLED or faults[0][1] != 3:
            raise ValueError(f"expected AP {STALLED} called back and then taken out of use while running: "
                             f"stalls {stalls}, faults {faults}")
        stranded = faults[0][2]
        fault_at = next(i for i, r in enumerate(rows) if FAULT.fullmatch(r))
        if next(i for i, r in enumerate(rows) if STALL.fullmatch(r)) > fault_at:
            raise ValueError("taken out of use before its slice was called back")
        leaked = [int(m.group(1)) for m in map(LEAKED.fullmatch, rows) if m]
        if stranded == 0 or stranded not in leaked:
            raise ValueError(f"the program on AP {STALLED} (pid {stranded}) was not kept: leaked {leaked}")
        run = runs.get(stranded)
        if run is None or run.exit != -2 or run.freed_all:
            raise ValueError(f"pid {stranded} should end as lost with its frames kept: {run}")
        # Nothing ran there after the fault: programs started after it.
        for m in map(SPAWN.fullmatch, rows[fault_at:]):
            if m and runs.get(int(m.group(2))) and runs[int(m.group(2))].ran & 1 << STALLED:
                raise ValueError(f"pid {m.group(2)} ran on AP {STALLED} after it was taken out of use")
        cores = {int(m.group(1)): m.group(2) for m in map(CORE.fullmatch, rows) if m}
        if cores.get(STALLED) != "fault":
            raise ValueError(f"the report shows AP {STALLED} as {cores.get(STALLED)}")
    for name, pid in want:
        run = runs.get(pid)
        if run is None:
            raise ValueError(f"{name} pid {pid} never exited")
        if pid == stranded:
            continue
        if not run.freed_all:
            raise ValueError(f"{name} pid {pid} left frames behind")
        if name == "simd" and run.exit != 0:
            raise ValueError(f"simd pid {pid} exited {run.exit}: its registers were "
                             + ("not initial" if run.exit == 3 else "changed"))
        if name == "spin" and run.exit != -9:
            raise ValueError(f"spin pid {pid} exited {run.exit}, not killed")
        if run.ran >> cpus:
            raise ValueError(f"pid {pid} ran on a CPU that does not exist")
        if run.ran & (1 << run.cpu) == 0:
            raise ValueError(f"pid {pid} ended on CPU {run.cpu} without running there")

    # Spread: the spins between them ran on as many APs as there were (the
    # stopped AP and its spin aside).
    aps_used = 0
    for pid in range(1, spins + 1):
        if pid != stranded:
            aps_used |= runs[pid].ran & ~1
    usable = cpus - 1 - int(stall)
    if cpus > 1 and bin(aps_used).count("1") < min(spins - int(stall), usable):
        raise ValueError(f"the spins ran on APs {aps_used:#x} only")

    # A kill of a spin whose slice ran on an AP called it back by IPI, and
    # the AP took the recall before the spin exited. One between slices
    # needs none.
    recalls = []
    for i, row in enumerate(rows):
        if m := RECALL.fullmatch(row):
            recalls.append((i, int(m.group(1)), int(m.group(2)), m.group(3)))
    taken = [(i, int(m.group(1)), int(m.group(2))) for i, m in
             ((i, RECALLED.fullmatch(r)) for i, r in enumerate(rows)) if m]
    # Back on its AP either way: by the recall, or by a slice end the
    # recall crossed. Only the first counts as a call back by IPI.
    back = sorted(taken + [(i, int(m.group(1)), int(m.group(2))) for i, m in
                           ((i, CROSSED.fullmatch(r)) for i, r in enumerate(rows)) if m])
    killed_on_ap = 0
    for pid in range(1, spins + 1):
        run = runs[pid]
        if run.cpu == 0 or pid == stranded:
            continue
        exit_at = next(i for i, r in enumerate(rows) if (m := EXIT.fullmatch(r)) and int(m.group(2)) == pid)
        kill = [i for i, p, c, why in recalls if p == pid and why == "kill" and i < exit_at]
        if len(kill) > 1:
            raise ValueError(f"spin pid {pid} was called back twice for its kill")
        if not kill:
            continue
        cpu = next(c for i, p, c, why in recalls if i == kill[0])
        if cpu != run.cpu or not any(p == pid and c == cpu and kill[0] < i < exit_at for i, p, c in back):
            raise ValueError(f"spin pid {pid}'s kill recall to CPU {cpu} was not taken there before its exit")
        killed_on_ap += any(p == pid and c == cpu and kill[0] < i < exit_at for i, p, c in taken)
    if cpus > 1 and killed_on_ap == 0:
        raise ValueError("no kill called a running spin back by IPI")

    pins = [(int(m.group(1)), int(m.group(2), 16)) for m in map(AFFINITY.fullmatch, rows) if m]
    want_pins = ([simd_move(cpus, stall)] if simd_move(cpus, stall) else []) + ([PIN[:2]] if pinned else [])
    if pins != want_pins:
        raise ValueError(f"affinity lines {pins}, expected {want_pins}")
    # The first simd went from an AP to the BSP in mid-run, its registers
    # intact (it exited 0 above).
    if moved_simd := simd_move(cpus, stall):
        run = runs[moved_simd[0]]
        if run.cpu != 0 or run.ran & 1 == 0 or run.ran & ~1 == 0 or run.migrations == 0:
            raise ValueError(f"simd pid {run.pid} did not move from an AP to the BSP: "
                             f"cpu {run.cpu} ran {run.ran:#x} migrations {run.migrations}")
    # The pinned spin moved to CPU 2 and stayed.
    if pinned:
        pid, mask, cpu = PIN
        run = runs[pid]
        if run.cpu != cpu:
            raise ValueError(f"pinned spin ended on CPU {run.cpu}, not {cpu}")
        after = next(i for i, r in enumerate(rows) if (m := AFFINITY.fullmatch(r)) and int(m.group(1)) == pid)
        moves = [(i, m) for i, m in ((i, MIGRATE.fullmatch(r)) for i, r in enumerate(rows)) if i > after and m and int(m.group(1)) == pid]
        if not moves or any(int(m.group(3)) != cpu for _, m in moves):
            raise ValueError("the pinned spin did not move to its CPU, or moved somewhere it may not run")
        # It was running when pinned: called back by IPI, the slice taken
        # back on its old AP, then moved, so it never ran in two places.
        first, move = moves[0]
        old = int(move.group(2))
        called = [i for i, p, c, why in recalls if p == pid and c == old and why == "affinity" and after < i < first]
        took = [i for i, p, c in back if p == pid and c == old and called and called[0] < i < first]
        if old != 0 and (len(called) != 1 or not took):
            raise ValueError(f"the pinned spin moved off AP {old} without a recall taken there first")
        if run.ran & (1 << old) == 0 or run.ran & (1 << cpu) == 0:
            raise ValueError(f"the pinned spin's CPUs {run.ran:#x} miss {old} or {cpu}")

    # Each CPU a program ran on acknowledged its retirement round.
    downs = {int(m.group(1)): (int(m.group(2), 16), int(m.group(3), 16)) for m in map(SHOOTDOWN.fullmatch, rows) if m}
    rounds = 0
    for run in runs.values():
        if run.pid != stranded and bin(run.ran).count("1") > 1:
            got = downs.get(run.pid)
            if got is None or got[0] != run.ran or got[1] != run.ran:
                raise ValueError(f"pid {run.pid} ran on {run.ran:#x} without a full TLB round: {got}")
            rounds += 1
    moved = sum(1 for run in runs.values() if run.migrations)
    # Moves of a running program: a recall for the move, the slice taken
    # back on that CPU, then the move from it.
    live = 0
    for i, pid, cpu, why in recalls:
        if why not in ("move", "affinity"):
            continue
        took = next((j for j, p, c in taken if p == pid and c == cpu and j > i), None)
        if took is not None and any((m := MIGRATE.fullmatch(r)) and int(m.group(1)) == pid and int(m.group(2)) == cpu
                                    for r in rows[took:]):
            live += 1
    return (f"{cpus} CPUs: {len(online)} APs online, FPU {mode}, TLB {tlb}"
            + (f" ({warm} slices kept their entries, {cold} dropped them)" if on
               else " (the CPU reports no PCID)" if not has_pcid else " (CR3 did not allow PCID)")
            + f", {spins} spins on APs {aps_used:#x}, "
            f"both simd runs kept their registers"
            + (" (one moved to the BSP in mid-run)" if simd_move(cpus, stall) else "")
            + f", {killed_on_ap} kills called back by IPI, "
            f"{moved} programs moved ({live} while running, by recall IPI), {rounds} TLB rounds acknowledged"
            + (", spin 1 pinned to CPU 2" if pinned else "")
            + (f"; AP {STALLED} stopped answering: called back, taken out of use, pid {stranded}'s frames kept "
               "and nothing placed there after" if stall else ""))


def boot(iso: Path, cpus: int, model: str, stall: bool = False) -> tuple[list[str], int, list[list[float]]]:
    """The serial log, the keyboard bytes typed, and the share of a host
    CPU each virtual CPU used in the two idle windows."""
    with tempfile.TemporaryDirectory(prefix="wolfos-desktop-smp-") as tmp:
        qmp_path = Path(tmp) / "qmp.sock"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-cpu", model, "-m", "512M", "-smp", str(cpus),
               "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
               "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
               "-action", "panic=shutdown", "-qmp", f"unix:{qmp_path},server=on,wait=off"]
        proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, bufsize=0)
        deadline = time.monotonic() + TIMEOUT
        output = bytearray()
        qmp = None
        sent = 0
        idle: list[list[float]] = []
        try:
            qmp = Qmp(qmp_path, deadline)

            def keys(*names: str) -> None:
                nonlocal sent
                sent += sum(key_bytes(name) for name in names)
                qmp.keys(*names)

            wait_for(proc, output, b"WOLFOS_DESKTOP_READY ", deadline)
            wait_for(proc, output, b"focus=terminal\r\n", deadline)

            def command(text: str, marker: bytes) -> None:
                start = len(output)
                keys(*typed(text))
                wait_for(proc, output, marker, deadline, start=start)

            idle.append(idle_shares(proc, qmp))
            command("layout us", b"WOLFOS_DESKTOP_COMMAND name=layout_us\r\n")
            spins, pinned = plan(cpus, stall)
            for pid in range(1, spins + 1):
                command("run spin &", f"WOLFOS_APP_SPAWN name=spin pid={pid} ".encode())
            lost = 0
            if stall:
                # AP 2 stops; the watchdog calls it back, then gives up.
                wait_for(proc, output, f"WOLFOS_SMP_CORE_FAULT cpu={STALLED} ".encode(), deadline)
                wait_for(proc, output, b"\r\n", deadline, start=bytes(output).index(b"WOLFOS_SMP_CORE_FAULT"))
                found = re.search(rb"WOLFOS_SMP_CORE_FAULT cpu=\d+ state=\d+ pid=(\d+)", bytes(output))
                lost = int(found.group(1)) if found else 0
            moved_simd = simd_move(cpus, stall)
            for pid in (spins + 1, spins + 2):
                # The simd to be moved runs as "simd m": it keeps checking
                # its registers until it has run on an AP and then on the
                # BSP, so the move cannot come too late (ADR-0371).
                follow = " m" if moved_simd and pid == moved_simd[0] else ""
                command(f"run simd{follow} &", f"WOLFOS_APP_SPAWN name=simd pid={pid} ".encode())
            if moved_simd:
                # Move it in mid-run: once a slice of it has come back from
                # an AP.
                pid, mask = moved_simd
                wait_for(proc, output, f"WOLFOS_APP_ON_AP pid={pid} ".encode(), deadline)
                # Typed once: a key lost on the way fails `check_keys`.
                command(f"taskset {pid} 0x{mask:x}", f"WOLFOS_APP_AFFINITY pid={pid} mask=0x{mask:x}\r\n".encode())
            for pid in (spins + 1, spins + 2):
                wait_for(proc, output, f"WOLFOS_APP_EXIT name=simd pid={pid} ".encode(), deadline)
            # Let the balancer settle once simd is gone: a spin it moved to
            # the BSP while simd crowded an AP goes back to an idle AP, and
            # each spin then runs alone, without a break, on its own AP.
            time.sleep(2.0)
            if pinned:
                # Spin 1 is running: the pin calls it back by IPI and moves it.
                pid, mask, cpu = PIN
                command(f"taskset {pid} 0x{mask:x}", f"WOLFOS_APP_MIGRATE pid={pid} from=".encode())
                time.sleep(1.0)
            command("smp", b"WOLFOS_DESKTOP_COMMAND name=smp\r\n")
            for pid in range(1, spins + 1):
                if pid == lost:
                    continue
                command(f"kill {pid}", f"WOLFOS_APP_EXIT name=spin pid={pid} ".encode())
            idle.append(idle_shares(proc, qmp))
            # The count line comes as Enter goes down, so that key's break
            # code is never sent: every byte sent is then one the count
            # must hold.
            start = len(output)
            keys(*typed("poweroff")[:-1])
            time.sleep(KEYS_DRAIN)
            qmp.send(key("ret", True))
            sent += 1
            wait_for(proc, output, b"WOLFOS_ACPI_POWEROFF ", deadline, start=start)
            proc.wait(timeout=max(1.0, deadline - time.monotonic()))
            output.extend(proc.stdout.read())
        finally:
            if qmp is not None:
                qmp.sock.close()
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        return [row.rstrip("\r") for row in bytes(output).decode(errors="replace").splitlines()], sent, idle


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("iso", type=Path)
    parser.add_argument("--cpus", default="1,2,4,8,16")
    parser.add_argument("--cpu-model", default="max")
    parser.add_argument("--fpu", default="xsave+avx", help="FPU mode the CPU model must give; 'any' for none")
    parser.add_argument("--stall", action="store_true", help="the desktop-ap-stall flavor: AP 2 stops answering")
    args = parser.parse_args()
    if not args.iso.is_file():
        print(f"no ISO at {args.iso}")
        return 2
    failed = 0
    for cpus in (int(c) for c in args.cpus.split(",")):
        rows: list[str] = []
        try:
            rows, sent, idle = boot(args.iso, cpus, args.cpu_model, args.stall)
            print("PASS: " + check(rows, cpus, None if args.fpu == "any" else args.fpu, args.stall)
                  + ", " + check_keys(rows, sent) + ", " + check_usage(rows, cpus)
                  + ", " + check_idle(idle, cpus, args.stall))
        except (ValueError, TimeoutError, RuntimeError, subprocess.TimeoutExpired) as error:
            failed += 1
            print(f"FAIL: {cpus} CPUs: {error}")
            print("\n".join(r for r in rows if r.startswith(("WOLFOS_APP", "WOLFOS_SMP", "WOLFOS_CPU"))))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
