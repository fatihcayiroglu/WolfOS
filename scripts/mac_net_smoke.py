#!/usr/bin/env python3
"""A program for macOS uses the network from the real desktop (ADR-0544).

The same as scripts/linux_net_smoke.py, with `net` from tests/mac: it calls this
host and is called, once the user has allowed both, and on a network made here
it looks names up with `getaddrinfo`, which is WolfDarwin's own.
"""
from pathlib import Path
import sys

from linux_net_smoke import Caller, both


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO PROGRAMS", file=sys.stderr)
        return 2
    return both(sys.argv[1], lambda: Caller("mac", "net", (51, 52), ("data", "data/mac"), {
        "/net": ((Path(sys.argv[2]) / "net").read_bytes(), "data/mac/bin/net"),
    }))


if __name__ == "__main__":
    raise SystemExit(main())
