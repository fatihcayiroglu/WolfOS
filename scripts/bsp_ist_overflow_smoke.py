#!/usr/bin/env python3
"""The BSP's #DF handler overflows its own IST stack into the IST guard.

Early in kmain the BSP removes the 4 KiB page below its 20 KiB #DF IST
stack from the active page tables (ADR-0180), then removes the page below
its 128 KiB kernel stack (ADR-0145). This smoke build overflows the kernel
stack first, which delivers #DF on the IST. That handler then pushes from
just above the IST bottom. The CPU cannot store the #PF frame on the IST
guard, so it takes #DF again on a fresh IST top; the second handler checks
CR2, the saved RSP and its own RSP, prints one line and exits QEMU.
Emulator evidence only, not physical hardware.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

IST_GUARD = ("WOLFOS_BSP_IST_GUARD guarded=1 first_refusal=none ist_kib=20 guard_kib=4 "
             "hhdm_alias=unguarded")
STACK_GUARD = ("WOLFOS_BSP_STACK_GUARD guarded=1 first_refusal=none stack_kib=128 guard_kib=4 "
               "hhdm_alias=unguarded")
OK = re.compile(
    r"WOLFOS_BSP_IST_OVERFLOW_OK vector=8 error=0"
    r" cr2_ist_guard_offset=0x([0-9a-f]+) saved_rsp_ist_bottom_offset=0x([0-9a-f]+)"
    r" handler_on_fresh_ist=1 double_faults=2"
)


def validate(output: str, returncode: int) -> bool:
    lines = output.splitlines()
    if lines.count(IST_GUARD) != 1 or lines.count(STACK_GUARD) != 1 or returncode != 33:
        return False
    if any(line.startswith(("WOLFOS_BSP_IST_OVERFLOW_FAIL", "WOLFOS_BSP_STACK_OVERFLOW",
                            "WOLFOS_EXCEPTION_DF", "WOLFOS_PANIC", "WOLFOS_ERROR")) for line in lines):
        return False
    ok = [index for index, line in enumerate(lines) if OK.fullmatch(line)]
    if len(ok) != 1 or sum(line.startswith("WOLFOS_BSP_IST_OVERFLOW_OK") for line in lines) != 1:
        return False
    if not lines.index(IST_GUARD) < lines.index(STACK_GUARD) < ok[0]:
        return False
    match = OK.fullmatch(lines[ok[0]])
    cr2, rsp = int(match.group(1), 16), int(match.group(2), 16)
    # The fault lands on a push slot inside the IST guard; the saved stack
    # pointer is at most the two pushes above the IST bottom.
    return cr2 < 0x1000 and cr2 % 8 == 0 and rsp <= 0x10 and rsp % 8 == 0


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: bsp_ist_overflow_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-bsp-ist-overflow-") as tmp:
        log = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
            "-boot", "d", "-serial", f"file:{log}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=60, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: BSP IST overflow QEMU timed out")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: QEMU missing")
            return 2
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        if not validate(output, run.returncode):
            print(f"FAIL: no single verified BSP IST guard-page #DF (exit={run.returncode})")
            return 1
        print("PASS: the BSP #DF handler overflowed its IST stack into the unmapped IST guard page"
              " and took #DF again on a fresh IST top")
        return 0


if __name__ == "__main__":
    sys.exit(main())
