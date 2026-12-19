#!/usr/bin/env python3
"""Validate a real CPL3 blocked wait, peer IRQs and exact wake/retirement."""
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from ap_ring3_dual_elf_smoke import HEX, GUEST, PROOF, validate as validate_dual
from ap_ring3_fx_migration_smoke import expected_signature

PREFIX = "WOLFOS_AP_RING3_BLOCK_"
COUNTS = "block_traps=1 arm_traps=1 arm_iret_returns=1 timer_traps=3 dispatch_iret_returns=4"
SCHED = PREFIX + "SCHED blocked=1 wakes=1 timers=3 eois=3 local_resumes=2 migrations=2 stale_claims=6 stale_wait_ops=2 slots_scrubbed=4 queue_empty=1"
TICK = re.compile(PREFIX + r"TICK round=(\d+) cpu=(\d+) "
                  + rf"root={HEX} rsp0={HEX} sig={HEX} rip={HEX} irq_flags={HEX} resume_flags={HEX}"
                  + r" progress=1 eoi=1 blocked=1 queued=1 idle_empty=1 active=0 pinned=14 reap_refused=1")


def waiting(cpu, root, rsp0):
    return PREFIX + f"WAIT slot=0 cpu={cpu} root={root:#x} rsp0={rsp0:#x} sig={expected_signature(0):#x} generation=1 syscall=1 timer=0"


def wake(src, dst):
    return PREFIX + f"WAKE slot=0 cpu={src} source={src} destination={dst} generation=1 after_ticks=3 duplicate_denied=1 cancel_denied=1"


def terminal(slot, cpu, root, rsp0):
    return PREFIX + f"TERMINAL slot={slot} cpu={cpu} root={root:#x} rsp0={rsp0:#x} sig={expected_signature(slot):#x} gprs=15 xmm=16 x87=8 baseline=1 done=1"


def validate(output, exit_code, cpus):
    if any("WOLFOS_AP_RING3_" + k in output for k in (
        "DUAL_OK", "DUAL_GUEST", "FX_MIGRATE_", "TIMER_MIGRATE_", "MIGRATE_",
        "CONTEXT_MIGRATE_", "REPEAT_", "BLOCK_ERROR",
    )):
        return False
    lines = output.splitlines()
    rows = [row for row in lines if PREFIX in row]
    if len(rows) != 11 or rows[7] != SCHED:
        return False
    if not all(row.startswith(PREFIX) for row in rows):
        return False
    guests = [rows[8].replace(PREFIX, "WOLFOS_AP_RING3_DUAL_", 1),
              rows[9].replace(PREFIX, "WOLFOS_AP_RING3_DUAL_", 1).replace(" traps=5 restored=", " traps=2 restored=", 1)]
    if " traps=2 restored=" not in rows[8] or " traps=5 restored=" not in rows[9] or COUNTS not in rows[10]:
        return False
    proof = rows[10].replace(PREFIX, "WOLFOS_AP_RING3_DUAL_", 1).replace(COUNTS, "first_traps=2 iret_returns=2", 1)
    mapping = dict(zip(rows[8:], [*guests, proof]))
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
    if rows[0] != waiting(lapics[0], roots[0], stacks[0]) or rows[4] != wake(*lapics):
        return False
    for i, row in enumerate(rows[1:4], 1):
        m = TICK.fullmatch(row)
        if not m:
            return False
        values = m.groups()
        if tuple(map(int, values[:2])) != (i, lapics[1]):
            return False
        root, stack, sig, rip, raw, flags = (int(v, 16) for v in values[2:])
        if (root, stack, sig) != (roots[1], stacks[1], expected_signature(1)):
            return False
        if rip - base not in (0x129, 0x130, 0x132, 0x139):
            return False
        if flags not in (0x203, 0x246) or raw & ~(1 << 16) != flags or (rip - base == 0x139 and flags != 0x246):
            return False
    return rows[5:7] == [terminal(s, lapics[s^1], roots[s], stacks[s^1]) for s in range(2)]


def run(iso, cpus):
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-block-") as tmp:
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
            print(f"FAIL ({cpus} vCPUs): blocked scheduler proof, exit={proc.returncode}")
            print(proc.stderr.decode(errors="replace"))
            return False
        print(f"PASS ({cpus} vCPUs): blocked syscall, three peer IRQs, exact wake, migrations and reap")
        return True


def main():
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ring3_blocking_scheduler_smoke.py ISO")
        return 2
    return 0 if all([run(Path(sys.argv[1]), cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
