#!/usr/bin/env python3
"""Validate every queued, resumed and retired slice of the bounded SMP fixture."""
import re
import sys
import subprocess
import tempfile
from pathlib import Path
from ap_ring3_dual_elf_smoke import HEX, GUEST, PROOF, validate as validate_dual
from ap_ring3_fx_migration_smoke import expected_signature

PREFIX = "WOLFOS_AP_RING3_REPEAT_"
COUNTS = "arm_traps=2 arm_iret_returns=2 timer_traps=10 migration_iret_returns=10"
SCHED = PREFIX + "SCHED rounds=5 timers=10 eois=10 migrations=10 voluntary=0 stale_queued=10 stale_running=8 slots_scrubbed=10 queue_empty=1"
SLICE = re.compile(PREFIX + r"SLICE round=(\d+) slot=(\d+) src=(\d+) dst=(\d+) "
                   + rf"root={HEX} src_rsp0={HEX} dst_rsp0={HEX} sig={HEX} rip={HEX} irq_flags={HEX} resume_flags={HEX}"
                   + r" progress=1 eoi=1 claim=1 scrubbed=1")


def gap(n):
    return PREFIX + f"GAP round={n} queued=2 active=0 done=0 pinned=14 reap_refused=1"


def terminal(slot, cpu):
    return PREFIX + f"TERMINAL slot={slot} cpu={cpu} sig={expected_signature(slot):#x} slices=5 gprs=15 xmm=16 x87=8 baseline=1 done=1"


def validate(output, exit_code, cpus):
    if any("WOLFOS_AP_RING3_" + k in output for k in (
        "DUAL_OK", "DUAL_GUEST", "FX_MIGRATE_", "TIMER_MIGRATE_", "MIGRATE_", "CONTEXT_MIGRATE_",
        "REPEAT_ERROR", "BLOCK_",
    )):
        return False
    lines = output.splitlines()
    rows = [row for row in lines if PREFIX in row]
    if len(rows) != 21 or rows[:5] != [gap(n) for n in range(1, 6)] or rows[17] != SCHED:
        return False
    if not all(row.startswith(PREFIX) for row in rows):
        return False
    guests = [row.replace(PREFIX, "WOLFOS_AP_RING3_DUAL_", 1).replace("traps=7 restored=", "traps=2 restored=", 1)
              for row in rows[18:20]]
    if any("traps=7 restored=" not in row for row in rows[18:20]):
        return False
    proof = rows[20].replace(PREFIX, "WOLFOS_AP_RING3_DUAL_", 1).replace(COUNTS, "first_traps=2 iret_returns=2", 1)
    if COUNTS not in rows[20]:
        return False
    mapping = dict(zip(rows[18:], [*guests, proof]))
    normalized = [mapping.get(row, row) for row in lines if PREFIX not in row or row in mapping]
    if not validate_dual("\n".join(normalized), exit_code, cpus):
        return False
    if lines.index("WOLFOS_BOOT_OK") >= lines.index(rows[0]):
        return False
    parsed = [GUEST.fullmatch(row).groups() for row in guests]
    roots = [int(vals[3], 16) for vals in parsed]
    stacks = [int(vals[5], 16) for vals in parsed]
    lapics = [int(vals[2]) for vals in parsed]
    base = int(PROOF.fullmatch(proof).group(4), 16) - 0x1000
    for i, row in enumerate(rows[5:15]):
        rnd, slot = i // 2 + 1, i % 2
        src = slot ^ ((rnd - 1) & 1)
        dst = src ^ 1
        m = SLICE.fullmatch(row)
        if not m:
            return False
        values = m.groups()
        if tuple(map(int, values[:4])) != (rnd, slot, lapics[src], lapics[dst]):
            return False
        root, src_stack, dst_stack, sig, rip, raw, flags = map(lambda x: int(x, 16), values[4:])
        if (root, src_stack, dst_stack, sig) != (roots[slot], stacks[src], stacks[dst], expected_signature(slot)):
            return False
        if rip - base not in (0x129, 0x130, 0x132, 0x139):
            return False
        if flags not in (0x203, 0x246) or raw & ~(1 << 16) != flags or (rip - base == 0x139 and flags != 0x246):
            return False
    return rows[15:17] == [terminal(slot, lapics[slot ^ 1]) for slot in range(2)]


def run(iso, cpus):
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-repeat-") as tmp:
        log = Path(tmp) / "serial.log"
        try:
            proc = subprocess.run([
                "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", str(cpus),
                "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", f"file:{log}",
                "-display", "none", "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            ], capture_output=True, timeout=90, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as exc:
            print(f"FAIL ({cpus} vCPUs): {exc}")
            print(log.read_text(errors="replace") if log.exists() else "")
            return False
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        if not validate(output, proc.returncode, cpus):
            print(f"FAIL ({cpus} vCPUs): repeated scheduler proof, exit={proc.returncode}")
            print(proc.stderr.decode(errors="replace"))
            return False
        print(f"PASS ({cpus} vCPUs): five real timer slices per guest, ten queue claims, exact state and reap")
        return True


def main():
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ring3_repeated_scheduler_smoke.py ISO")
        return 2
    return 0 if all([run(Path(sys.argv[1]), cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
