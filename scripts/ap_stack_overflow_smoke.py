#!/usr/bin/env python3
"""Four vCPUs: one AP overflows its real boot stack into its guard page.

The BSP removed every AP's guard page before starting the APs
(ADR-0138). The chosen AP then pushes below its stack bottom. The CPU
cannot store the #PF frame on the guard, so it takes #DF on the AP's
own IST stack; that handler records CR2, the saved RSP and its own RSP,
and the BSP checks them (ADR-0139). Emulator evidence only.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

GUARD = "WOLFOS_AP_STACK_GUARD slots=3 guarded=3 refused=0 first_refusal=none guard_kib=4 hhdm_alias=unguarded"
OK = re.compile(
    r"WOLFOS_AP_STACK_OVERFLOW_OK cpu=(\d+) vector=8 error=0"
    r" cr2_guard_offset=0x([0-9a-f]+) saved_rsp_bottom_offset=0x([0-9a-f]+) handler_on_ist=1"
)


def validate(output: str, returncode: int) -> bool:
    lines = output.splitlines()
    if lines.count(GUARD) != 1 or returncode != 33:
        return False
    if any(line.startswith(("WOLFOS_AP_STACK_OVERFLOW_FAIL", "WOLFOS_SMP_ERROR", "WOLFOS_SMP_TEST_FAILED",
                            "WOLFOS_EXCEPTION_DF", "WOLFOS_PANIC")) for line in lines):
        return False
    ok = [m for m in map(OK.fullmatch, lines) if m]
    if len(ok) != 1 or sum(line.startswith("WOLFOS_AP_STACK_OVERFLOW_OK") for line in lines) != 1:
        return False
    cpu, cr2, rsp = int(ok[0].group(1)), int(ok[0].group(2), 16), int(ok[0].group(3), 16)
    # The fault lands inside the 4 KiB guard on a push slot; the stack
    # pointer the CPU saved is at most the two pushes above the bottom.
    return 0 < cpu < 4 and cr2 < 0x1000 and cr2 % 8 == 0 and rsp <= 0x10 and rsp % 8 == 0


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_stack_overflow_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-ap-overflow-") as tmp:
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
            print("FAIL: AP stack overflow QEMU timed out")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: QEMU missing")
            return 2
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        if not validate(output, run.returncode):
            print(f"FAIL: no single verified AP guard-page #DF (exit={run.returncode})")
            return 1
        print("PASS: an AP overflowed its boot stack into the unmapped guard page and took #DF on its own IST stack")
        return 0


if __name__ == "__main__":
    sys.exit(main())
