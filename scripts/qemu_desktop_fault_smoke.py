#!/usr/bin/env python3
"""Every exception a program can raise ends that program and nothing else
(ADR-0514), on a machine with one processor and on another's.

`fault WORD` raises one. Before, the trap flag alone stopped the only
processor, and with it the machine.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import sys
import tempfile

from protected_desktop_smoke import Desktop

# What each raises. QEMU takes a stack at an address outside both halves for
# one that is not mapped; a processor raises 12. It takes the byte 0xf1 for
# no instruction, and has no SSE exceptions: that program ends by itself.
RAISED = {
    "kernel": {14}, "trace": {1}, "icebp": {1, 6}, "stack": {12, 14}, "x87": {16}, "sse": {19, None},
    "opcode": {6}, "divide": {0},
}
FAULT = re.compile(r"^WOLFOS_APP_FAULT name=fault pid=(\d+) vector=(\d+) error=\S+ rip=0x8000401\w{3} cpl=3$", re.M)
EXIT = re.compile(r"^WOLFOS_APP_EXIT name=fault pid=(\d+) exit=(-?\d+) .*\bframes_freed=[1-9]\d* pmm_no_leak=1$", re.M)


def check(text: str, words: list[str]) -> str | None:
    """Why `text` does not show each of `words` ending one program."""
    text = text.replace("\r", "")
    faults, exits = dict(FAULT.findall(text)), dict(EXIT.findall(text))
    for pid, word in enumerate(words, 1):
        vector = int(faults[str(pid)]) if str(pid) in faults else None
        want = {"backwards": "0"}.get(word, "2") if vector is None else "-1"
        if vector not in RAISED.get(word, {None}) or exits.get(str(pid)) != want:
            return f"{word}: vector {vector}, exit {exits.get(str(pid))}"
    for bad in ("WOLFOS_SMP_CORE_FAULT", "WOLFOS_SMP_CORE_STALL", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED"):
        if bad in text:
            return f"{bad} in the log"
    return None


def run(iso: Path, cpus: int) -> str:
    words = [*RAISED, "backwards", "trace"]
    with tempfile.TemporaryDirectory(prefix="wolfos-fault-") as tmp:
        # QEMU takes the last count it is given.
        desktop = Desktop(iso, Path(tmp), ["-smp", str(cpus)])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            for pid, word in enumerate(words, 1):
                desktop.enter(f"run fault {word}", f"WOLFOS_APP_EXIT name=fault pid={pid} ")
            desktop.enter("run hello", f"WOLFOS_APP_EXIT name=hello pid={len(words) + 1} exit=0 ")
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            text = desktop.text()
        except Exception:
            print(desktop.text()[-4000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()
    if problem := check(text, words):
        print(text[-6000:], file=sys.stderr)
        raise ValueError(f"{cpus} processors: {problem}")
    return f"PASS: {cpus} processors: {len(words)} programs raised every exception there is, each ended only itself"


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} ISO", file=sys.stderr)
        return 2
    try:
        with ThreadPoolExecutor(2) as pool:
            for line in pool.map(lambda cpus: run(Path(sys.argv[1]), cpus), (1, 2)):
                print(line, flush=True)
    except (ValueError, OSError, TimeoutError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
