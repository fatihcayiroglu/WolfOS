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
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

from qemu_desktop_session_smoke import Qmp, wait_for

TIMEOUT = 300.0
CPU = r"([0-9]|1[0-5])"
PREPARED = re.compile(r"WOLFOS_SMP_DESKTOP_PREPARED ok=([01]) cpus=(\d+) aps=(\d+)")
ONLINE = re.compile(rf"WOLFOS_SMP_DESKTOP_AP cpu={CPU} online=1")
FPU = re.compile(r"WOLFOS_APP_FPU mode=(off|fxsr|xsave|xsave_avx) xcr0=0x([0-9a-f]+) bytes=(\d+)")
SPAWN = re.compile(r"WOLFOS_APP_SPAWN name=(spin|simd) pid=(\d+) frames=(\d+)")
CPU_LINE = re.compile(rf"WOLFOS_APP_CPU name=(spin|simd) pid=(\d+) cpu={CPU} ran=0x([0-9a-f]+) slices=(\d+) migrations=(\d+)")
EXIT = re.compile(r"WOLFOS_APP_EXIT name=(spin|simd) pid=(\d+) exit=(-?\d+) cpl3=1 own_cr3=1 preemptive=1 "
                  r"syscalls=(\d+) ticks=(\d+) frames_freed=(\d+) pmm_no_leak=([01])")
RECALL = re.compile(rf"WOLFOS_APP_RECALL pid=(\d+) cpu={CPU} why=(kill|grant|move|affinity)")
RECALLED = re.compile(rf"WOLFOS_APP_RECALLED pid=(\d+) cpu={CPU}")
MIGRATE = re.compile(rf"WOLFOS_APP_MIGRATE pid=(\d+) from={CPU} to={CPU}")
SHOOTDOWN = re.compile(r"WOLFOS_APP_SHOOTDOWN pid=(\d+) targets=0x([0-9a-f]+) acked=0x([0-9a-f]+)")
AFFINITY = re.compile(r"WOLFOS_APP_AFFINITY pid=(\d+) mask=0x([0-9a-f]+)")
MAX_SPINS = 5
PIN = (1, 0x4, 2)  # pid, mask, the CPU it must end on
AMP = "shift-7"


def plan(cpus: int) -> tuple[int, bool]:
    """Spins to start, and whether one is pinned."""
    return min(max(cpus - 1, 1), MAX_SPINS), cpus >= 3


def simd_move(cpus: int) -> tuple[int, int] | None:
    """The simd moved to the BSP while it runs, and its mask."""
    return (plan(cpus)[0] + 1, 0x1) if cpus >= 2 else None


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


def check(rows: list[str], cpus: int, expect_fpu: str | None) -> str:
    """Raise ValueError unless the log shows what the module says."""
    spins, pinned = plan(cpus)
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
    for name, pid in want:
        run = runs.get(pid)
        if run is None:
            raise ValueError(f"{name} pid {pid} never exited")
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

    # Spread: the spins between them ran on as many APs as there were.
    aps_used = 0
    for pid in range(1, spins + 1):
        aps_used |= runs[pid].ran & ~1
    if cpus > 1 and bin(aps_used).count("1") < min(spins, cpus - 1):
        raise ValueError(f"the spins ran on APs {aps_used:#x} only")

    # A spin killed while on an AP was called back there first.
    recalls = []
    for i, row in enumerate(rows):
        if m := RECALL.fullmatch(row):
            recalls.append((i, int(m.group(1)), int(m.group(2)), m.group(3)))
    taken = [(i, int(m.group(1)), int(m.group(2))) for i, m in
             ((i, RECALLED.fullmatch(r)) for i, r in enumerate(rows)) if m]
    killed_on_ap = 0
    for pid in range(1, spins + 1):
        run = runs[pid]
        if run.cpu == 0:
            continue
        killed_on_ap += 1
        exit_at = next(i for i, r in enumerate(rows) if (m := EXIT.fullmatch(r)) and int(m.group(2)) == pid)
        kill = [i for i, p, c, why in recalls if p == pid and c == run.cpu and why == "kill" and i < exit_at]
        if len(kill) != 1 or not any(p == pid and c == run.cpu and kill[0] < i < exit_at for i, p, c in taken):
            raise ValueError(f"spin pid {pid} was killed on CPU {run.cpu} without a recall taken there")
    if cpus > 1 and killed_on_ap == 0:
        raise ValueError("no spin was on an AP when killed")

    pins = [(int(m.group(1)), int(m.group(2), 16)) for m in map(AFFINITY.fullmatch, rows) if m]
    want_pins = ([simd_move(cpus)] if simd_move(cpus) else []) + ([PIN[:2]] if pinned else [])
    if pins != want_pins:
        raise ValueError(f"affinity lines {pins}, expected {want_pins}")
    # The first simd went from an AP to the BSP in mid-run, its registers
    # intact (it exited 0 above).
    if moved_simd := simd_move(cpus):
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
        moves = [m for m in map(MIGRATE.fullmatch, rows[after:]) if m and int(m.group(1)) == pid]
        if any(int(m.group(3)) != cpu for m in moves):
            raise ValueError("the pinned spin moved somewhere it may not run")

    # Each CPU a program ran on acknowledged its retirement round.
    downs = {int(m.group(1)): (int(m.group(2), 16), int(m.group(3), 16)) for m in map(SHOOTDOWN.fullmatch, rows) if m}
    rounds = 0
    for run in runs.values():
        if bin(run.ran).count("1") > 1:
            got = downs.get(run.pid)
            if got is None or got[0] != run.ran or got[1] != run.ran:
                raise ValueError(f"pid {run.pid} ran on {run.ran:#x} without a full TLB round: {got}")
            rounds += 1
    moved = sum(1 for run in runs.values() if run.migrations)
    return (f"{cpus} CPUs: {len(online)} APs online, FPU {mode}, {spins} spins on APs {aps_used:#x}, "
            f"both simd runs kept their registers"
            + (" (one moved to the BSP in mid-run)" if simd_move(cpus) else "")
            + f", {killed_on_ap} kills called back by IPI, "
            f"{moved} programs moved, {rounds} TLB rounds acknowledged"
            + (", spin 1 pinned to CPU 2" if pinned else ""))


def boot(iso: Path, cpus: int, model: str) -> list[str]:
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
        try:
            qmp = Qmp(qmp_path, deadline)
            wait_for(proc, output, b"WOLFOS_DESKTOP_READY ", deadline)
            wait_for(proc, output, b"focus=terminal\r\n", deadline)

            def command(text: str, marker: bytes) -> None:
                start = len(output)
                qmp.keys(*typed(text))
                wait_for(proc, output, marker, deadline, start=start)

            command("layout us", b"WOLFOS_DESKTOP_COMMAND name=layout_us\r\n")
            spins, pinned = plan(cpus)
            for pid in range(1, spins + 1):
                command("run spin &", f"WOLFOS_APP_SPAWN name=spin pid={pid} ".encode())
            for pid in (spins + 1, spins + 2):
                command("run simd &", f"WOLFOS_APP_SPAWN name=simd pid={pid} ".encode())
            if moved_simd := simd_move(cpus):
                # Let it run on its AP first: it moves in mid-run.
                time.sleep(2.0)
                pid, mask = moved_simd
                command(f"taskset {pid} 0x{mask:x}", f"WOLFOS_APP_AFFINITY pid={pid} mask=0x{mask:x}\r\n".encode())
            if pinned:
                pid, mask, _ = PIN
                command(f"taskset {pid} 0x{mask:x}", f"WOLFOS_APP_AFFINITY pid={pid} mask=0x{mask:x}\r\n".encode())
            for pid in (spins + 1, spins + 2):
                wait_for(proc, output, f"WOLFOS_APP_EXIT name=simd pid={pid} ".encode(), deadline)
            # Let the balancer settle once simd is gone: a spin it moved to
            # the BSP while simd crowded an AP goes back to an idle AP.
            time.sleep(2.0)
            command("smp", b"WOLFOS_DESKTOP_COMMAND name=smp\r\n")
            for pid in range(1, spins + 1):
                command(f"kill {pid}", f"WOLFOS_APP_EXIT name=spin pid={pid} ".encode())
            start = len(output)
            qmp.keys(*typed("poweroff"))
            wait_for(proc, output, b"WOLFOS_ACPI_POWEROFF ", deadline, start=start)
            proc.wait(timeout=max(1.0, deadline - time.monotonic()))
            output.extend(proc.stdout.read())
        finally:
            if qmp is not None:
                qmp.sock.close()
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        return [row.rstrip("\r") for row in bytes(output).decode(errors="replace").splitlines()]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("iso", type=Path)
    parser.add_argument("--cpus", default="1,2,4,8,16")
    parser.add_argument("--cpu-model", default="max")
    parser.add_argument("--fpu", default="xsave_avx", help="FPU mode the CPU model must give; 'any' for none")
    args = parser.parse_args()
    if not args.iso.is_file():
        print(f"no ISO at {args.iso}")
        return 2
    failed = 0
    for cpus in (int(c) for c in args.cpus.split(",")):
        rows: list[str] = []
        try:
            rows = boot(args.iso, cpus, args.cpu_model)
            print("PASS: " + check(rows, cpus, None if args.fpu == "any" else args.fpu))
        except (ValueError, TimeoutError, RuntimeError, subprocess.TimeoutExpired) as error:
            failed += 1
            print(f"FAIL: {cpus} CPUs: {error}")
            print("\n".join(r for r in rows if r.startswith(("WOLFOS_APP", "WOLFOS_SMP", "WOLFOS_CPU"))))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
