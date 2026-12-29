#!/usr/bin/env python3
"""QEMU acceptance for the machine's sensors (ADR-0478).

QEMU has no battery, so it is given a laptop's table, scripts/acpi/laptop.asl,
whose programs read what this test puts at the I/O ports of QEMU's
`pc-testdev`. WolfOS runs them while its desktop is used. The power button
is QEMU's own. No embedded controller and no real battery is involved.
"""
import argparse
import pathlib
import re
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor

from qemu_desktop_screens_smoke import READY, Guest

TABLE = pathlib.Path(__file__).with_name("acpi") / "laptop.aml.hex"
FOUND = re.compile(r"WOLFOS_SENSORS adapters=(\d+) lids=(\d+) batteries=(\d+) zones=(\d+) fans=(\d+) controller=(\d) button=(\w+)\r?\n")
NAMES = re.compile(r"WOLFOS_ACPI_NAMES tables=(\d+) names=(\d+) left_out=(\d+) first_error=\S+ all=(\d)\r?\n")
# On the wall, closed, taken out, failing.
WALL, SHUT, GONE, WILD = 1, 2, 4, 8


def said(charge, adapter, lid_open, warmest, fan, warm=0, hot=0):
    some = lambda value: "None" if value is None else f"Some({value})"
    return re.escape(f"WOLFOS_SENSORS_READ charge={some(charge)} adapter=Some({adapter}) lid_open=Some({lid_open}) "
                     f"warmest={some(warmest)} fan={some(fan)} warm={warm} too_hot={hot}")


def put(guest, left, state, warm, turn):
    """What the table's programs read from now on."""
    for port, value in enumerate((left, state, warm, turn), 0xe0):
        answer = guest.qmp.run("human-monitor-command", **{"command-line": f"o /b {port:#x} {value:#x}"})
        if answer.strip():
            raise ValueError(f"QEMU didn't take port {port:#x}: {answer}")


def laptop(iso, folder):
    table = folder / "laptop.aml"
    table.write_bytes(bytes.fromhex(TABLE.read_text())[36:])
    guest = Guest(iso, ["VGA,id=one"], folder, more=[
        "-device", "pc-testdev", "-acpitable", f"sig=SSDT,rev=2,oem_id=WOLFOS,oem_table_id=LAPTOP,data={table}"])
    try:
        guest.wait(READY, seconds=240)
        names = guest.wait(NAMES.pattern).groups()
        if int(names[0]) < 2 or names[2:] != ("0", "1"):
            raise ValueError(f"tables not read whole: {names}")
        if guest.wait(FOUND.pattern).groups() != ("1", "1", "1", "1", "1", "0", "fixed"):
            raise ValueError("not every sensor was found")
        for values, line in (
            ((57, 0, 41, 23), said("(57, Discharging, Some(136), false)", "false", "true", 410, 2300)),
            ((57, WALL | SHUT, 90, 0), said("(57, Charging, Some(103), false)", "true", "false", 900, 0, warm=1)),
            ((100, WALL, 30, 9), said("(100, Idle, None, false)", "true", "true", 300, 900)),
            ((50, WALL | GONE, 105, 9), said(None, "true", "true", 1050, 900, warm=1, hot=1)),
        ):
            start = guest.mark()
            put(guest, *values)
            guest.wait(line, start, seconds=30)
        print("PASS: battery, charger, lid, temperature and fan are followed", flush=True)

        start = guest.mark()
        put(guest, 9, 0, 40, 9)
        guest.wait(said(r"(9, Discharging, Some(21), false)", "false", "true", 400, 900), start, seconds=30)
        guest.type("sensors")
        guest.wait("WOLFOS_DESKTOP_COMMAND name=sensors", start)
        # A battery whose programs fail is gone after a while; the others and
        # the desktop go on.
        start = guest.mark()
        put(guest, 9, WILD, 44, 9)
        guest.wait(said(None, "false", "true", 440, 900), start, seconds=60)
        start = guest.mark()
        put(guest, 9, WILD, 45, 9)
        guest.wait(said(None, "false", "true", 450, 900), start, seconds=30)
        print("PASS: a battery that fails is no longer shown, and the rest goes on", flush=True)
        pressed(guest)
        print("PASS: the power button of a laptop switches it off", flush=True)
    except Exception:
        print(guest.text[-4000:])
        raise
    finally:
        guest.close()


def pressed(guest):
    start = guest.mark()
    guest.qmp.run("system_powerdown")
    guest.wait("WOLFOS_POWER_BUTTON", start, seconds=20)
    guest.wait("WOLFOS_ACPI_POWEROFF ", start, seconds=40)
    deadline = time.monotonic() + 20
    while guest.proc.poll() is None:
        if time.monotonic() > deadline:
            raise ValueError("the machine is still on")
        time.sleep(0.1)


def bare(iso, folder):
    """QEMU's own tables tell of no sensor, and nothing is made up."""
    guest = Guest(iso, ["VGA,id=one"], folder)
    try:
        guest.wait(READY, seconds=240)
        names = guest.wait(NAMES.pattern).groups()
        if names[2:] != ("0", "1") or guest.wait(FOUND.pattern).groups() != ("0", "0", "0", "0", "0", "0", "fixed"):
            raise ValueError(f"QEMU's own tables: {names}")
        time.sleep(5)
        if "WOLFOS_SENSORS_READ" in guest.text:
            raise ValueError("a machine without sensors told of some")
        print(f"PASS: QEMU's own tables have {names[1]} names and no sensor", flush=True)
        pressed(guest)
        print("PASS: the power button switches a machine without sensors off", flush=True)
    except Exception:
        print(guest.text[-4000:])
        raise
    finally:
        guest.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("iso", type=pathlib.Path)
    iso = parser.parse_args().iso
    with tempfile.TemporaryDirectory() as folder:
        base = pathlib.Path(folder)
        with ThreadPoolExecutor(max_workers=2) as pool:
            jobs = []
            for name, test in (("laptop", laptop), ("bare", bare)):
                (base / name).mkdir()
                jobs.append(pool.submit(test, iso, base / name))
            for job in jobs:
                job.result()
    return 0


if __name__ == "__main__":
    sys.exit(main())
