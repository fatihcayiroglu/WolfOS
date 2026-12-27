#!/usr/bin/env python3
"""QEMU acceptance for programs that start programs (ADR-0439).

`install hello` and `run family apps/hello.elf` are typed. `family` starts
`reader`, `fault`, `spin`, four times `count`, and the installed `hello`; it
checks each one's exit status itself, ends `spin` and every `count`, and is
refused a program outside apps/, one that does not exist and a fifth child.
Here each start and end is read from the log: every child is one of
`family`'s, ended before it, and gave its frames back.
"""
from __future__ import annotations

from pathlib import Path
import re
import subprocess
import sys

from qemu_desktop_install_smoke import boot, commands_of

SPAWN = re.compile(r"WOLFOS_APP_SPAWN name=(\w+) pid=(\d+) frames=\d+")
CHILD = re.compile(r"WOLFOS_APP_CHILD pid=(\d+) parent=(\d+)")
EXIT = re.compile(r"WOLFOS_APP_EXIT name=(\w+) pid=(\d+) exit=(-?\d+) .* pmm_no_leak=([01])")
CHILDREN = [("reader", 0), ("fault", -1), ("spin", -9), *[("count", -9)] * 4, ("hello", 0)]


def check(rows: list[str]) -> str:
    spawned = [(int(m[2]), m[1]) for row in rows if (m := SPAWN.fullmatch(row))]
    ends = [(int(m[2]), (m[1], int(m[3])), m[4]) for row in rows if (m := EXIT.fullmatch(row))]
    if not spawned or spawned[0][1] != "family" or [name for _, name in spawned[1:]] != [name for name, _ in CHILDREN]:
        raise ValueError(f"started {spawned}")
    family = spawned[0][0]
    children = [(int(m[1]), int(m[2])) for row in rows if (m := CHILD.fullmatch(row))]
    if children != [(pid, family) for pid, _ in spawned[1:]]:
        raise ValueError(f"family {family} has the children {children}")
    if not ends or ends[-1][:2] != (family, ("family", 0)) or any(kept != "1" for *_, kept in ends):
        raise ValueError(f"family did not end last and well, or frames were lost: {ends}")
    if sorted(ends[:-1]) != sorted((pid, want, "1") for (pid, _), want in zip(spawned[1:], CHILDREN)):
        raise ValueError(f"the children ended {ends[:-1]}")
    if commands_of(rows) != ["layout_us", "install", "run", "poweroff"]:
        raise ValueError(f"commands {commands_of(rows)}")
    return f"family started {len(children)} programs, saw each one's end and ended {sum(end == -9 for _, end in CHILDREN)} of them"


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: qemu_desktop_family_smoke.py ISO")
        return 2
    try:
        rows = boot(None, ["layout us", "install hello", "run family apps/hello.elf"], cd=Path(sys.argv[1]).resolve(),
                    before_poweroff="WOLFOS_APP_EXIT name=family ")
        print("PASS: " + check(rows))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
