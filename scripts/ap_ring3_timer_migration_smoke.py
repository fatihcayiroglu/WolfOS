#!/usr/bin/env python3
"""Require actual local AP timer/EOI and CPL3 cross-AP migration evidence."""
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from ap_ring3_dual_elf_smoke import GUEST, HEX, PROOF, validate as validate_dual
from ap_ring3_context_migration_smoke import GAP

IRQ_SUMMARY = "WOLFOS_AP_RING3_TIMER_MIGRATE_IRQS armed=2 irq=2 eoi=2 stopped=2 voluntary_migrations=0"
CONTEXT = re.compile(
    r"WOLFOS_AP_RING3_TIMER_MIGRATE_CONTEXT slot=(\d+) src=(\d+) dst=(\d+) "
    + rf"root={HEX} src_rsp0={HEX} dst_rsp0={HEX} gprs=15 irq_flags={HEX} resume_flags={HEX} final_flags=0x203 "
    + rf"stack_word={HEX} saved_rip={HEX} final_rip={HEX} user_rsp={HEX} claims=1 resumed=1"
)
GUEST_MARKER = "WOLFOS_AP_RING3_TIMER_MIGRATE_GUEST"
FINAL = "WOLFOS_AP_RING3_TIMER_MIGRATE_OK"
BASE_GUEST = "WOLFOS_AP_RING3_DUAL_GUEST"
BASE_FINAL = "WOLFOS_AP_RING3_DUAL_OK"
COUNTS = "arm_traps=2 arm_iret_returns=2 timer_traps=2 migration_iret_returns=2"


def validate(output: str, exit_code: int, cpus: int) -> bool:
    return validate_timer_layout(output, exit_code, cpus, first_offset=0x62)


def validate_timer_layout(output: str, exit_code: int, cpus: int, *, first_offset: int) -> bool:
    if first_offset not in (0x62, 0x129):
        return False
    if first_offset == 0x62 and "WOLFOS_AP_RING3_FX_MIGRATE_" in output:
        return False
    lines = output.splitlines()
    irqs = [line for line in lines if "WOLFOS_AP_RING3_TIMER_MIGRATE_IRQS" in line]
    gaps = [line for line in lines if "WOLFOS_AP_RING3_MIGRATE_GAP" in line]
    contexts = [line for line in lines if "WOLFOS_AP_RING3_TIMER_MIGRATE_CONTEXT" in line]
    guests = [line for line in lines if GUEST_MARKER in line]
    finals = [line for line in lines if FINAL in line]
    if irqs != [IRQ_SUMMARY] or gaps != [GAP] or len(contexts) != 2 or len(guests) != 2 or len(finals) != 1:
        return False
    if any(token in output for token in (
        BASE_GUEST, BASE_FINAL, "WOLFOS_AP_RING3_MIGRATE_OK", "WOLFOS_AP_RING3_MIGRATE_CONTEXT",
        "WOLFOS_AP_RING3_TIMER_MIGRATE_ERROR", "WOLFOS_AP_RING3_MIGRATE_ERROR",
    )):
        return False
    # Translate only the exact authenticated timer-mode count/marker
    # extensions to reuse the existing strict base topology and PMM gate.
    if finals[0].count(COUNTS) != 1 or any(row.count(" traps=3 ") != 1 for row in guests):
        return False
    base_final = finals[0].replace(FINAL, BASE_FINAL, 1).replace(COUNTS, "first_traps=2 iret_returns=2", 1)
    base_guests = [row.replace(GUEST_MARKER, BASE_GUEST, 1).replace(" traps=3 ", " traps=2 ", 1) for row in guests]
    normalized = output.replace(finals[0], base_final, 1)
    for original, base in zip(guests, base_guests):
        normalized = normalized.replace(original, base, 1)
    if not validate_dual(normalized, exit_code, cpus):
        return False
    order = [lines.index(row) for row in ["WOLFOS_BOOT_OK", IRQ_SUMMARY, GAP, *contexts, *guests, finals[0]]]
    if order != sorted(order):
        return False
    proof = PROOF.fullmatch(base_final)
    assert proof is not None
    data = int(proof.groups()[3], 16)
    g = [GUEST.fullmatch(row) for row in base_guests]
    if any(row is None for row in g):
        return False
    for slot, line in enumerate(contexts):
        match = CONTEXT.fullmatch(line)
        if not match:
            return False
        vals = match.groups()
        num, src, dst = map(int, vals[:3])
        root, source_stack, dest_stack, irq_flags, resume_flags, tag, rip, final_rip, rsp = (
            int(v, 16) for v in vals[3:]
        )
        own, peer = g[slot].groups(), g[slot ^ 1].groups()
        if (num, src, dst) != (slot, int(own[2]), int(peer[2])) or src == dst:
            return False
        if (root, source_stack, dest_stack) != (int(own[3], 16), int(own[5], 16), int(peer[5], 16)):
            return False
        # RIP must name one of the actual linked spin instructions, not
        # an INT80 continuation outside the spin. RF is the only bit the
        # trampoline is allowed to clear at destination IRET.
        if irq_flags & ~(1 << 16) != resume_flags:
            return False
        first_rip = data - 0x1000 + first_offset
        if rip in (first_rip, first_rip + 2):
            if resume_flags not in (0x203, 0x246):
                return False
        elif rip == first_rip + 9:
            if resume_flags != 0x246:
                return False
        else:
            return False
        if (tag, final_rip, rsp) != ((0x51001110, 0x51003310)[slot], first_rip + 0x15, data + 0x1ff8):
            return False
    return True


def run(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-user-timer-migrate-") as tmp:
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
            print(f"FAIL ({cpus} vCPUs): timer migration proof, exit={proc.returncode}")
            print(proc.stderr.decode(errors="replace"))
            return False
        print(f"PASS ({cpus} vCPUs): two actual CPL3 timer IRQs/EOIs, two migrated user frames, 14-frame reap")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ring3_timer_migration_smoke.py ISO")
        return 2
    return 0 if all([run(Path(sys.argv[1]), cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
