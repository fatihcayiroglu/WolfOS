#!/usr/bin/env python3
"""ADR-0199 QEMU smoke: a write through a kernel stack page's read-only
HHDM alias takes a supervisor write protection #PF, and the frame keeps
its contents."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile

from hhdm_stack_alias_evidence import validate_hhdm_stack_alias_evidence

BEGIN = "WOLFOS_HHDM_ALIAS_FAULT_TEST_BEGIN slot=ap0 page=lowest"
FAULT = "WOLFOS_EXCEPTION_PF vector=14"
OK = "WOLFOS_HHDM_ALIAS_FAULT_OK vector=14 present=1 write=1 supervisor=1 cr2=alias frame_unchanged=1"
FAIL = "WOLFOS_HHDM_ALIAS_FAULT_FAIL"


def validate(output: str, returncode: int) -> str | None:
    """None when the run proves the fault, else why it does not."""
    lines = [line.strip() for line in output.splitlines()]
    if any(line.startswith(FAIL) for line in lines):
        return "the kernel reported a failure"
    problem = validate_hhdm_stack_alias_evidence(output)
    if problem is not None:
        return f"aliases not protected: {problem}"
    alias = next(i for i, line in enumerate(lines) if line.startswith("WOLFOS_HHDM_STACK_ALIAS "))
    begins = [i for i, line in enumerate(lines) if line == BEGIN]
    oks = [i for i, line in enumerate(lines) if line == OK]
    faults = [i for i, line in enumerate(lines) if line.startswith(FAULT + " ")]
    if len(begins) != 1 or len(oks) != 1:
        return "the begin and OK lines must each appear exactly once"
    if len(faults) != 1:
        return f"expected exactly one page fault, saw {len(faults)}"
    if not alias < begins[0] < faults[0] < oks[0]:
        return "lines out of order"
    if any(lines[oks[0] + 1:]):
        return "output continued after the OK line"
    if returncode != 33:
        return f"expected QEMU debug-exit 33, got {returncode}"
    return None


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: hhdm_alias_fault_smoke.py out/wolfos-hhdm-alias-fault.iso")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-hhdm-alias-fault-") as tmp:
        log = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
            "-boot", "d", "-serial", f"file:{log}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=45, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: QEMU did not finish in 45 seconds")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 2
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        problem = validate(output, run.returncode)
        if problem is not None:
            print(f"FAIL: {problem}")
            print(run.stderr.decode(errors="replace"))
            return 1
        print("PASS: a write through a stack page's read-only HHDM alias faulted and left the frame unchanged")
        return 0


if __name__ == "__main__":
    sys.exit(main())
