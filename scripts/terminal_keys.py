#!/usr/bin/env python3
"""What is typed for `tests/linux/typed.c` and `tests/windows/typed`, part by part (ADR-0551), and a
terminal of this machine's Linux to type it in."""
from __future__ import annotations

import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import sys
import termios
import time

from qemu_desktop_session_smoke import wait_for

# "<" is Backspace and "^" the arrow up.
# Keys as QEMU calls them, and what Linux' terminal gives for them.
NAMED = {
    " ": ("spc", b" "), "<": ("backspace", b"\x7f"), "\r": ("ret", b"\r"), "^": ("up", b"\x1b[A"),
    "\x03": ("ctrl-c", b"\x03"), "\x04": ("ctrl-d", b"\x04"),
    **{letter: (key, letter.encode()) for letter, key in {
        "$": "shift-4", "*": "shift-8", "(": "shift-9", ")": "shift-0", ">": "shift-dot", "?": "shift-slash", "-": "minus", ".": "dot",
    }.items()},
}
# What is typed once so many children have ended, a part each.
PARTS = list(enumerate(["helpp< wolf\r", "ab\x04", "\x04", "one two\r", "x^\r", "abc", "\x03\r\x04", "lost\x03", "\x03"], 1))
# `tests/windows/typed` has a child more by then, which its Ctrl-C ended.
WINDOWS = [*PARTS, (11, "\x03"), (12, "x^")]
END = 45
# At a shell: what is typed, once so many programs of it have ended.
SHELL = [
    ("echo $((6*7)) > said\r", 0),
    # Written until Ctrl-D.
    ("cat >> said\rhelpp<\r\x04", 0),
    ("cat\r", 1),
    # Ctrl-C ends the program and not the shell.
    ("\x03", 1),
    ("echo $? >> said\r", 2),
    ("exit 3\r", 2),
]
SHELL_SAID = "42\nhelp\n130\n"
SHELL_END = 3


def keys(part: str) -> list[str]:
    """For QEMU's keyboard."""
    return [NAMED[letter][0] if letter in NAMED else letter for letter in part]


def type_in(desktop, start: str, name: str, parts=tuple(PARTS)) -> None:
    """Start `typed` so at WolfOS's desktop and type its parts. `name` is how the
    log calls it."""
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    for children_before, part in parts:
        ended(desktop, at, pid, children_before)
        desktop.qmp.keys(*keys(part))
    finish(desktop, at, name, pid, END)


def type_shell(desktop, start: str, name: str) -> None:
    at = len(desktop.output)
    pid = begin(desktop, start, name)
    for part, before in SHELL:
        ended(desktop, at, pid, before)
        if part == "\x03":
            # Once it is there. It may not be the terminal's yet: then again.
            wait(desktop, lambda: started(desktop, pid) > before, desktop.deadline, "the shell started nothing")
            while children(desktop, at, pid) == before:
                desktop.qmp.keys(*keys(part))
                try:
                    wait(desktop, lambda: children(desktop, at, pid) > before, min(desktop.deadline, time.monotonic() + 3), "")
                except TimeoutError:
                    if time.monotonic() > desktop.deadline:
                        raise
        else:
            desktop.qmp.keys(*keys(part))
    finish(desktop, at, name, pid, SHELL_END)


def wait(desktop, is_so, deadline: float, what: str) -> None:
    while not is_so():
        if time.monotonic() > deadline:
            raise TimeoutError(what)
        # The log grows while it is waited for.
        try:
            wait_for(desktop.proc, desktop.output, b"\n", min(deadline, time.monotonic() + 1), start=len(desktop.output))
        except TimeoutError:
            pass


def text_of(desktop, at: int = 0) -> str:
    return bytes(desktop.output[at:]).decode(errors="replace").replace("\r", "")


def started(desktop, pid: int) -> int:
    return sum(int(child) > pid for child in re.findall(r"^WOLFOS_APP_CHILD pid=(\d+) ", text_of(desktop), re.M))


def children(desktop, at: int, pid: int) -> int:
    return sum(int(child) > pid for child in re.findall(r"^WOLFOS_APP_EXIT name=\S+ pid=(\d+) .*$\n", text_of(desktop, at), re.M))


def ended(desktop, at: int, pid: int, count: int) -> None:
    wait(desktop, lambda: children(desktop, at, pid) >= count, desktop.deadline, f"{count} programs did not end:\n{text_of(desktop, at)[-2000:]}")


def begin(desktop, start: str, name: str) -> int:
    pid = max((int(pid) for pid in re.findall(r"^WOLFOS_APP_SPAWN name=\S+ pid=(\d+) ", text_of(desktop), re.M)), default=0) + 1
    desktop.deadline = time.monotonic() + 120
    desktop.enter(start, f"WOLFOS_APP_SPAWN name={name} pid={pid} ")
    return pid


def finish(desktop, at: int, name: str, pid: int, end: int) -> None:
    mark = f"WOLFOS_APP_EXIT name={name} pid={pid} "
    desktop.wait(mark, at)
    at = desktop.output.index(mark.encode(), at)
    desktop.wait("\r\n", at)
    if f" exit={end} " not in (row := desktop.output[at:].split(b"\r\n")[0].decode()):
        raise ValueError(f"what was typed: want {end}: {row}")


def typed(part: str) -> bytes:
    return b"".join(NAMED[letter][1] if letter in NAMED else letter.encode() for letter in part)


def on_linux(program: Path, seconds: float = 60) -> tuple[int, str]:
    """How the program ends in a terminal of this machine, and what it shows."""
    pid, terminal = pty.fork()
    if pid == 0:
        # A new one has no size.
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 25, 80, 0, 0))
        os.execv(program, [str(program)])
    said, deadline = b"", time.monotonic() + seconds
    try:
        os.set_blocking(terminal, False)
        left = list(PARTS)
        while time.monotonic() < deadline:
            if select.select([terminal], [], [], 0.05)[0]:
                try:
                    said += os.read(terminal, 4096)
                except OSError:
                    break
            if left and f"part {left[0][0]}".encode() in said:
                # It says so just before it reads.
                time.sleep(0.05)
                os.write(terminal, typed(left.pop(0)[1]))
        else:
            os.kill(pid, 9)
    finally:
        os.close(terminal)
    return os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]), said.decode(errors="replace")


if __name__ == "__main__":
    code, text = on_linux(Path(sys.argv[1]))
    print(text)
    raise SystemExit(code != END)
