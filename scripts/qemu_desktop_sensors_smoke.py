#!/usr/bin/env python3
"""QEMU acceptance for the machine's sensors (ADR-0478) and for what WolfOS
does by them (ADR-0487, ADR-0510, ADR-0511).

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


def brightest(shot):
    """Of all the pixels' reds, greens and blues of a capture."""
    return max(shot[2])


def saving(iso, folder):
    """The screen darkens, heat slows the machine, and a hot, empty or shut
    one is switched off, but not before its user was told."""
    table = folder / "laptop.aml"
    table.write_bytes(bytes.fromhex(TABLE.read_text())[36:])
    guest = Guest(iso, ["VGA,id=one"], folder, more=[
        "-device", "pc-testdev", "-acpitable", f"sig=SSDT,rev=2,oem_id=WOLFOS,oem_table_id=LAPTOP,data={table}"])
    light = lambda how: f"WOLFOS_POWER_LIGHT light={how} profile=saver"
    try:
        guest.wait(READY, seconds=240)
        guest.wait(FOUND.pattern)
        start = guest.mark()
        put(guest, 57, 0, 41, 23)
        guest.wait(r"WOLFOS_SENSORS_READ charge=Some\(\(57", start, seconds=30)
        guest.type("layout us")
        guest.type("power saver")
        guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED", start)
        guest.wait("WOLFOS_POWER_CEILING percent=50 heat=0", start)
        lit = brightest(guest.capture("one"))
        guest.wait(light("Dim"), start, seconds=90)
        time.sleep(1)
        dim = brightest(guest.capture("one"))
        guest.wait(light("Dark"), start, seconds=90)
        time.sleep(1)
        dark = brightest(guest.capture("one"))
        if not (lit >= 0xc0 and 0 < dim <= 0x3f and dark == 0):
            raise ValueError(f"brightest pixels: lit={lit} dim={dim} dark={dark}")
        start = guest.mark()
        # This key lights the screen and is not typed: "zpower" is no command.
        guest.press("z")
        guest.wait(light("On"), start, seconds=10)
        time.sleep(1)
        if brightest(guest.capture("one")) != lit:
            raise ValueError("the screen isn't as bright as before")
        guest.type("power")
        guest.wait("WOLFOS_DESKTOP_COMMAND name=power", start)
        print("PASS: an unused screen is dimmed, then dark, and a key only lights it", flush=True)

        start = guest.mark()
        put(guest, 57, SHUT, 41, 23)
        guest.wait(light("Dark"), start, seconds=20)
        put(guest, 57, 0, 41, 23)
        guest.wait(light("On"), start, seconds=20)
        print("PASS: the screen is dark while the lid is closed", flush=True)

        start = guest.mark()
        put(guest, 57, 0, 90, 23)
        for percent, heat in ((40, 10), (30, 20), (20, 30)):
            guest.wait(f"WOLFOS_POWER_CEILING percent={percent} heat={heat}", start, seconds=30)
        put(guest, 57, 0, 105, 23)
        guest.wait(r"WOLFOS_POWER_WARNING reason=too_hot seconds=\d+", start, seconds=30)
        put(guest, 57, 0, 41, 23)
        guest.wait("WOLFOS_POWER_CALM", start, seconds=20)
        guest.wait("WOLFOS_POWER_CEILING percent=50 heat=0", start, seconds=90)
        print("PASS: heat slows the machine and is warned of, and coolness gives the speed back", flush=True)

        start = guest.mark()
        put(guest, 2, 0, 41, 23)
        guest.wait(r"WOLFOS_POWER_WARNING reason=battery_empty seconds=\d+", start, seconds=30)
        put(guest, 2, WALL, 41, 23)
        guest.wait("WOLFOS_POWER_CALM", start, seconds=20)
        put(guest, 2, 0, 41, 23)
        guest.wait("WOLFOS_POWER_WARNING reason=battery_empty", start=guest.mark(), seconds=30)
        guest.wait("WOLFOS_POWER_OFF reason=battery_empty", start, seconds=90)
        off(guest, start)
        print("PASS: an empty battery is warned of, a charger saves it, and without one the machine goes off", flush=True)
    except Exception:
        print(guest.text[-4000:])
        raise
    finally:
        guest.close()


def shining(iso, folder):
    """The screen's own light is what was chosen, and goes down with it."""
    table, lamp = folder / "laptop.aml", folder / "lamp"
    table.write_bytes(bytes.fromhex(TABLE.read_text())[36:])
    guest = Guest(iso, ["VGA,id=one"], folder, more=[
        "-device", "pc-testdev", "-acpitable", f"sig=SSDT,rev=2,oem_id=WOLFOS,oem_table_id=LAPTOP,data={table}",
        "-chardev", f"file,id=lamp,path={lamp}", "-device", "isa-debugcon,iobase=0x5e9,chardev=lamp"])
    level = lambda percent, why: f"WOLFOS_PANEL_LIGHT_SET percent={percent} for={why}\r?\n"
    try:
        guest.wait(READY, seconds=240)
        guest.wait(r"WOLFOS_PANEL_LIGHT levels=8 lowest=5 highest=100 now=Some\(80\)")
        put(guest, 57, 0, 41, 23)
        # The host has the processors' meter; the battery has its own.
        guest.wait("WOLFOS_ENERGY meter=0")
        guest.type("energy")
        guest.wait("WOLFOS_DESKTOP_COMMAND name=energy")
        for command, percent in (("brightness 55", 60), ("brightness up", 80), ("brightness down", 60), ("brightness auto", 80), ("brightness 40", 40)):
            start = guest.mark()
            guest.type(command)
            guest.wait(level(percent, "On"), start, seconds=20)
        start = guest.mark()
        guest.type("power saver")
        guest.wait(level(25, "Dim"), start, seconds=90)
        guest.wait(level(5, "Dark"), start, seconds=90)
        guest.press("z")
        guest.wait(level(40, "On"), start, seconds=10)
        put(guest, 57, SHUT, 41, 23)
        guest.wait(level(5, "Dark"), guest.mark(), seconds=20)
        said = list(lamp.read_bytes())
        if said != [60, 80, 60, 80, 40, 25, 5, 40, 5]:
            raise ValueError(f"the screen was made {said} bright")
        print("PASS: the machine's own screen is as bright as chosen, and dark when nobody looks", flush=True)
    except Exception:
        print(guest.text[-4000:])
        raise
    finally:
        guest.close()


def pressed(guest):
    start = guest.mark()
    guest.qmp.run("system_powerdown")
    guest.wait("WOLFOS_POWER_BUTTON", start, seconds=20)
    off(guest, start)


def off(guest, start):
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
        with ThreadPoolExecutor(max_workers=4) as pool:
            jobs = []
            for name, test in (("laptop", laptop), ("bare", bare), ("saving", saving), ("shining", shining)):
                (base / name).mkdir()
                jobs.append(pool.submit(test, iso, base / name))
            for job in jobs:
                job.result()
    return 0


if __name__ == "__main__":
    sys.exit(main())
