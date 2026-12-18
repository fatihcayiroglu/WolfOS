#!/usr/bin/env python3
"""Require exact cross-AP syscall migration evidence, not just two AP exits."""
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from ap_ring3_dual_elf_smoke import GUEST, HEX, PROOF, validate as validate_dual

GAP = "WOLFOS_AP_RING3_MIGRATE_GAP detached=2 active=0 claimed=0 done=0 pinned=14 reap_refused=1"
CONTEXT = re.compile(
    r"WOLFOS_AP_RING3_MIGRATE_CONTEXT slot=(\d+) src=(\d+) dst=(\d+) "
    + rf"root={HEX} src_rsp0={HEX} dst_rsp0={HEX} gprs=15 flags=0x3 "
    + rf"stack_word={HEX} saved_rip={HEX} final_rip={HEX} user_rsp={HEX} claims=1 resumed=1"
)
FINAL = "WOLFOS_AP_RING3_MIGRATE_OK"
BASE_FINAL = "WOLFOS_AP_RING3_DUAL_OK"


def validate(output: str, exit_code: int, cpus: int) -> bool:
    lines = output.splitlines()
    gaps = [line for line in lines if "WOLFOS_AP_RING3_MIGRATE_GAP" in line]
    contexts = [line for line in lines if "WOLFOS_AP_RING3_MIGRATE_CONTEXT" in line]
    finals = [line for line in lines if FINAL in line]
    guests = [line for line in lines if "WOLFOS_AP_RING3_DUAL_GUEST" in line]
    if gaps != [GAP] or len(contexts) != 2 or len(finals) != 1 or len(guests) != 2:
        return False
    if BASE_FINAL in output or any("WOLFOS_AP_RING3_MIGRATE_ERROR" in line for line in lines):
        return False
    # Preserve all original exact topology, mapping, PMM, boot and failure
    # checks. Only the unique positive marker has a different name.
    base_final = finals[0].replace(FINAL, BASE_FINAL, 1)
    if not validate_dual(output.replace(finals[0], base_final, 1), exit_code, cpus):
        return False
    order = [lines.index(row) for row in ["WOLFOS_BOOT_OK", GAP, *contexts, *guests, finals[0]]]
    if order != sorted(order):
        return False
    match = PROOF.fullmatch(base_final)
    assert match is not None  # validate_dual checked this already
    user_data = int(match.groups()[3], 16)
    guest_matches = [GUEST.fullmatch(line) for line in guests]
    for slot, line in enumerate(contexts):
        ctx = CONTEXT.fullmatch(line)
        if ctx is None or any(g is None for g in guest_matches):
            return False
        vals = ctx.groups()
        num, src, dest = map(int, vals[:3])
        root, src_stack, dst_stack, stack_word, saved_rip, final_rip, rsp = (int(v, 16) for v in vals[3:])
        own = guest_matches[slot].groups()
        peer = guest_matches[slot ^ 1].groups()
        if (num, src, dest) != (slot, int(own[2]), int(peer[2])) or src == dest:
            return False
        if (root, src_stack, dst_stack) != (int(own[3], 16), int(own[5], 16), int(peer[5], 16)):
            return False
        if stack_word != (0x51001110, 0x51003310)[slot]:
            return False
        if (saved_rip, final_rip, rsp) != (user_data - 0xf9e, user_data - 0xf95, user_data + 0x1ff8):
            return False
    return True


def run(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-user-migrate-") as tmp:
        log = Path(tmp) / "serial.log"
        try:
            result = subprocess.run([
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
        if not validate(output, result.returncode, cpus):
            print(f"FAIL ({cpus} vCPUs): AP migration evidence, exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(f"PASS ({cpus} vCPUs): two actual cross-AP CPL3 IRET returns, 15 GPRs each, exact 14-frame reap")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ring3_context_migration_smoke.py ISO")
        return 2
    return 0 if all([run(Path(sys.argv[1]), cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
