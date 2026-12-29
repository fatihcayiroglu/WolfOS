#!/usr/bin/env python3
"""The desktop's first processor sleeps when it has nothing to do (ADR-0495).

1. With nothing running and no device to look after, it sleeps past the clock's
   ticks and loses none: the ticks agree with the HPET.
2. While a program runs on another processor it sleeps too, and still answers
   the keyboard at once.
3. With a USB keyboard and a network behind each kind of remapping unit it
   sleeps past the ticks as well (ADR-0496): their interrupts wake it, so a
   key typed on that keyboard is answered long before the next look would be.

How much of a host processor QEMU uses says nothing of a machine's power."""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import AMD_UNIT_DEVICE, NETWORK, UNIT_DEVICE, USB, Desktop
from qemu_desktop_smp_smoke import idle_shares

# Percent of a host CPU. A processor that waits awake uses 100.
IDLE_MOST, BESIDE_MOST, BUSY_LEAST = 10.0, 40.0, 60.0
# Seconds the guest is left alone.
QUIET = 12
# The network's own first steps are looked after at each tick.
SETTLED = 11
# Left alone the desktop looks at its devices once a second.
KEYS, ANSWERED = 6, 0.4
BELL = re.compile(r"(?m)^WOLFOS_DEVICE_BELL name=(\w+) by=(msix?) vector=0x([0-9a-f]+) cpu=0 permits=1\r?$")


def check_clock(text: str, quiet: float) -> str | None:
    """What is wrong with the clock's account of the sleeps."""
    found = re.search(r"(?m)^WOLFOS_IDLE_CLOCK naps=(\d+) slept_past=(\d+) ticks=(\d+) ms=(\d+)\r?$", text)
    if not found:
        return "no account of the sleeps"
    naps, past, ticks, ms = map(int, found.groups())
    if not naps or past < quiet * 100 / 2:
        return f"it slept past {past} ticks in {naps} sleeps; {quiet} s with nothing to do have {quiet * 100:.0f}"
    if ms < quiet * 1000 / 2:
        return f"the HPET counted {ms} ms in {quiet} s"
    # A tick on either side, and what a busy host makes of QEMU's timers: some
    # ticks come late there, but one lost or won in every sleep is too much.
    if abs(ticks * 10 - ms) > 30 + ms / 200:
        return f"{ticks} ticks of 10 ms in {ms} ms"
    return None


def check_shares(alone: list[float], beside: list[float]) -> str | None:
    if len(alone) != 2 or len(beside) != 2:
        return f"not two processors: {alone} {beside}"
    if max(alone) > IDLE_MOST:
        return f"with nothing to do they used {alone} percent"
    if beside[1] < BUSY_LEAST:
        return f"the program had {beside[1]} percent of its processor"
    if beside[0] > BESIDE_MOST:
        return f"the first used {beside[0]} percent only waiting for the second"
    return None


def check_bells(text: str, waits: list[float]) -> str | None:
    """What is wrong with the devices' interrupts."""
    bells = [(name, vector) for name, _, vector in BELL.findall(text)]
    if bells != [("xhci", "d0"), ("e1000e", "d1")]:
        return f"interrupts of {bells}"
    for wrong in ("WOLFOS_DEVICE_BELL_NONE", "WOLFOS_DEVICE_BELL_SILENT", "WOLFOS_DEVICE_FAULT", "WOLFOS_DEVICES_ERROR"):
        if wrong in text:
            return f"{wrong} was reported"
    if len(re.findall(r"(?m)^WOLFOS_DEVICE_CLOSED name=(?:xhci|e1000e) ", text)) != 2:
        return "a device was not let go"
    if max(waits, default=1e9) > ANSWERED:
        return f"keys were answered after {waits} s"
    return None


def with_devices(iso: Path, unit: list[str]) -> str:
    waits = []
    with tempfile.TemporaryDirectory(prefix="wolfos-bells-") as tmp:
        desktop = Desktop(iso, Path(tmp), [*unit, *USB, *NETWORK])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.wait("WOLFOS_NET_ONLINE ")
            time.sleep(SETTLED + QUIET)
            alone = idle_shares(desktop.proc, desktop.qmp)
            for number in range(KEYS):
                # At another moment of the second each time.
                time.sleep(1.3 + number * 0.17)
                before = time.monotonic()
                desktop.enter("date", "WOLFOS_DESKTOP_COMMAND name=date\r\n")
                waits.append(round(time.monotonic() - before, 2))
            text = desktop.halt()
        except Exception:
            print(desktop.text()[-6000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()
    problem = check_bells(text, waits) or check_clock(text, QUIET)
    if not problem and max(alone) > IDLE_MOST:
        problem = f"with nothing to do they used {alone} percent"
    if problem:
        raise ValueError(problem)
    account = re.search(r"WOLFOS_IDLE_CLOCK [^\r\n]*", text).group()
    return f"idle at {alone[0]:.1f} percent, keys answered within {max(waits):.2f} s; {account}"


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-idle-") as tmp:
        desktop = Desktop(iso, Path(tmp), [])
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            time.sleep(QUIET)
            alone = idle_shares(desktop.proc, desktop.qmp)
            pid = desktop.start("spin", allow=False)
            beside = idle_shares(desktop.proc, desktop.qmp)
            desktop.enter(f"kill {pid}", f"WOLFOS_APP_EXIT name=spin pid={pid} ")
            time.sleep(QUIET)
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            text = desktop.text()
        except Exception:
            print(desktop.text()[-6000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()
    problem = check_shares(alone, beside) or check_clock(text, 2 * QUIET)
    if problem:
        raise ValueError(problem)
    print(f"PASS: idle at {alone[0]:.1f} percent of a host CPU and {beside[0]:.1f} while a program ran on the other; "
          + re.search(r"WOLFOS_IDLE_CLOCK [^\r\n]*", text).group())
    for name, unit in (("VT-d", UNIT_DEVICE), ("AMD-Vi", AMD_UNIT_DEVICE)):
        print(f"PASS: with a USB keyboard and a network behind {name} {with_devices(iso, unit)}")


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_desktop_idle_smoke.py NORMAL_ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
