#!/usr/bin/env python3
"""Fail when a function in a kernel image needs a stack frame larger than a
budget.

The boot stack is 256 KiB with a guard page below it (ADR-0145): a frame
that large ends in a double fault before anything is printed. Large frames
come from big values built or copied on the stack, such as a whole terminal
grid, which a host test cannot see. This reads the image's disassembly
(objdump) and adds up each function's prologue: `sub $N,%rsp`, and the
inline stack probe LLVM emits for frames over a page (`mov %rsp,%r11;
sub $N,%r11; loop: sub $0x1000,%rsp ...; sub $M,%rsp`).
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys

FUNCTION = re.compile(r"^[0-9a-f]+ <(.*)>:$")
SUB_RSP = re.compile(r"\bsub\s+\$0x([0-9a-f]+),%rsp\b")
SUB_R11 = re.compile(r"\bsub\s+\$0x([0-9a-f]+),%r11\b")
PROLOGUE = 48
PAGE = 0x1000


def frames(disassembly: str) -> dict[str, int]:
    """Each function's frame in bytes, from its first instructions."""
    sizes: dict[str, int] = {}
    name = None
    seen = 0
    probe = 0
    subs: list[int] = []

    def close() -> None:
        if name is None:
            return
        if probe:
            # The probe loop steps the page subtractions; what follows it
            # is the remainder.
            total = probe + sum(s for s in subs if s != PAGE)
        else:
            total = sum(subs)
        sizes[name] = max(sizes.get(name, 0), total)

    for line in disassembly.splitlines():
        match = FUNCTION.match(line)
        if match:
            close()
            name, seen, probe, subs = match.group(1), 0, 0, []
            continue
        if name is None or seen >= PROLOGUE or not line.strip():
            continue
        seen += 1
        if (m := SUB_R11.search(line)) and int(m.group(1), 16) < 1 << 63:
            # Taking away a negative number is a sum of the function's own.
            probe = int(m.group(1), 16)
        elif m := SUB_RSP.search(line):
            subs.append(int(m.group(1), 16))
    close()
    return sizes


def over(sizes: dict[str, int], budget: int) -> list[tuple[int, str]]:
    return sorted(((size, name) for name, size in sizes.items() if size > budget), reverse=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("image")
    parser.add_argument("--max-kib", type=int, default=32)
    args = parser.parse_args()
    try:
        text = subprocess.run(["objdump", "-d", "--no-show-raw-insn", "-C", args.image],
                              check=True, capture_output=True, text=True).stdout
    except (OSError, subprocess.CalledProcessError) as exc:
        print(f"FAIL: cannot disassemble {args.image}: {exc}")
        return 1
    sizes = frames(text)
    if not sizes:
        print("FAIL: no functions found")
        return 1
    budget = args.max_kib * 1024
    largest = max(sizes.items(), key=lambda item: item[1])
    bad = over(sizes, budget)
    for size, name in bad:
        print(f"FAIL: {name} needs a {size}-byte stack frame, over {budget}")
    if bad:
        return 1
    print(f"PASS: {len(sizes)} functions, largest frame {largest[1]} bytes ({largest[0]}), budget {budget}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
