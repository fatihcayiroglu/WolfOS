#!/usr/bin/env python3
"""Four vCPUs: one AP's #DF handler overflows its own IST into the IST guard.

Before starting the APs the BSP removes each AP's boot-stack guard page
(ADR-0138) and the guard page under each AP's 20 KiB #DF IST stack
(ADR-0180). The chosen AP runs its boot stack into its guard, which
delivers #DF on its IST (ADR-0139). That handler records what it saw and
then pushes from just above its IST bottom. The CPU cannot store the #PF
frame on the IST guard, so it takes #DF again on a fresh IST top; the
second handler records CR2, the saved RSP and its own RSP, and the BSP
checks both faults (ADR-0183). Emulator evidence only.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

STACK_GUARD = ("WOLFOS_AP_STACK_GUARD slots=3 guarded=3 refused=0 first_refusal=none guard_kib=4 "
               "hhdm_alias=unguarded")
IST_GUARD = ("WOLFOS_AP_IST_GUARD slots=3 guarded=3 refused=0 first_refusal=none ist_kib=20 "
             "guard_kib=4 hhdm_alias=unguarded")
OK = re.compile(
    r"WOLFOS_AP_IST_OVERFLOW_OK cpu=(\d+) vector=8 error=0"
    r" cr2_ist_guard_offset=0x([0-9a-f]+) saved_rsp_ist_bottom_offset=0x([0-9a-f]+)"
    r" handler_on_fresh_ist=1 double_faults=2"
)


def validate(output: str, returncode: int) -> bool:
    lines = output.splitlines()
    if lines.count(STACK_GUARD) != 1 or lines.count(IST_GUARD) != 1 or returncode != 33:
        return False
    if any(line.startswith(("WOLFOS_AP_STACK_OVERFLOW", "WOLFOS_SMP_ERROR", "WOLFOS_SMP_TEST_FAILED",
                            "WOLFOS_EXCEPTION_DF", "WOLFOS_PANIC")) for line in lines):
        return False
    ok = [index for index, line in enumerate(lines) if OK.fullmatch(line)]
    if len(ok) != 1 or sum(line.startswith("WOLFOS_AP_IST_OVERFLOW_OK") for line in lines) != 1:
        return False
    if not lines.index(IST_GUARD) < ok[0]:
        return False
    match = OK.fullmatch(lines[ok[0]])
    cpu, cr2, rsp = int(match.group(1)), int(match.group(2), 16), int(match.group(3), 16)
    # An AP, never the BSP; the fault lands on a push slot inside the IST
    # guard; the saved stack pointer is at most two pushes above the bottom.
    return 0 < cpu < 4 and cr2 < 0x1000 and cr2 % 8 == 0 and rsp <= 0x10 and rsp % 8 == 0


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ist_overflow_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-ist-overflow-") as tmp:
        log = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-smp", "4,sockets=1,cores=4,threads=1",
            "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
            "-boot", "d", "-serial", f"file:{log}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=60, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: AP IST overflow QEMU timed out")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: QEMU missing")
            return 2
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        if not validate(output, run.returncode):
            print(f"FAIL: no single verified AP IST guard-page #DF (exit={run.returncode})")
            return 1
        print("PASS: an AP's #DF handler overflowed its IST stack into the unmapped IST guard page"
              " and took #DF again on a fresh IST top")
        return 0


if __name__ == "__main__":
    sys.exit(main())
