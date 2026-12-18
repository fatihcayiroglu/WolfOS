#!/usr/bin/env python3
"""Real cross-AP user FXSAVE64 state and exact timer/reap evidence."""
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from ap_ring3_dual_elf_smoke import HEX
from ap_ring3_context_migration_smoke import GAP
from ap_ring3_timer_migration_smoke import FINAL as TIMER_FINAL, validate_timer_layout

FINAL = "WOLFOS_AP_RING3_FX_MIGRATE_OK"
STATE = re.compile(
    r"WOLFOS_AP_RING3_FX_MIGRATE_STATE slot=(\d+) xmm=16 x87=8 "
    + rf"fcw={HEX} fsw=0x0 ftw=0xff mxcsr={HEX} captured={HEX} terminal={HEX} "
    + r"restored=1 scrubbed=1 baseline=1"
)


def expected_signature(slot: int) -> int:
    """Independent FNV over known architectural values, not ELF/log data."""
    tag = 0x51000000 + (0x11, 0x33)[slot] * 256
    fcw = (0x37F, 0x77F)[slot]
    mxcsr = (0x1F80, 0x3F80)[slot]
    data = fcw.to_bytes(2, "little") + b"\0\0\xff" + mxcsr.to_bytes(4, "little")
    for i in range(8, 0, -1):
        data += (0x8000000000000000 + tag + i).to_bytes(8, "little") + b"\xff\x3f"
    for i in range(1, 17):
        data += (0x1122334400000000 + tag + i).to_bytes(8, "little")
        data += (0x99AABBCC00000000 + tag + i).to_bytes(8, "little")
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & ((1 << 64) - 1)
    return h


def validate(output: str, exit_code: int, cpus: int) -> bool:
    lines = output.splitlines()
    states = [line for line in lines if "WOLFOS_AP_RING3_FX_MIGRATE_STATE" in line]
    finals = [line for line in lines if FINAL in line]
    if len(states) != 2 or len(finals) != 1 or TIMER_FINAL in output or "WOLFOS_AP_RING3_FX_MIGRATE_ERROR" in output:
        return False
    normalized = output.replace(finals[0], finals[0].replace(FINAL, TIMER_FINAL, 1), 1)
    if not validate_timer_layout(normalized, exit_code, cpus, first_offset=0x129):
        return False
    contexts = [line for line in lines if "WOLFOS_AP_RING3_TIMER_MIGRATE_CONTEXT" in line]
    order = [lines.index(row) for row in [GAP, *states, *contexts, finals[0]]]
    if order != sorted(order):
        return False
    for slot, row in enumerate(states):
        state = STATE.fullmatch(row)
        if not state:
            return False
        n, fcw, mxcsr, captured, terminal = state.groups()
        if int(n) != slot or int(fcw, 16) != (0x37F, 0x77F)[slot] or int(mxcsr, 16) != (0x1F80, 0x3F80)[slot]:
            return False
        if int(captured, 16) != expected_signature(slot) or int(terminal, 16) != expected_signature(slot):
            return False
    return True


def run(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-fx-migrate-") as tmp:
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
            print(f"FAIL ({cpus} vCPUs): FX migration proof, exit={proc.returncode}")
            print(proc.stderr.decode(errors="replace"))
            return False
        print(f"PASS ({cpus} vCPUs): two cross-AP IRQ migrations, 16 XMM + 8 x87 each, control and exact reap")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ring3_fx_migration_smoke.py ISO")
        return 2
    return 0 if all([run(Path(sys.argv[1]), cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
