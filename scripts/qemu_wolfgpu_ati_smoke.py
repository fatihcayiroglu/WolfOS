#!/usr/bin/env python3
"""WolfGPU on QEMU's ATI cards (ADR-0466): the normal desktop with a Rage 128
Pro and with a Radeon RV100, each beside the same desktop on a standard VGA,
which the CPU alone paints.

The 2D engine has to prove itself before it is used. Sizes are set and their
pictures compared, pixel by pixel, with the standard VGA's. A window is dragged
about, over other windows and partly off the screen, at 100% and at 150%, and
the magnifier follows the pointer: what the engine moved, and what the CPU
moved in the standard VGA's memory, is compared with a screen that stands upside
down, which is only ever painted. The card may reach no memory of the machine: its
bus mastering has to be off.

QEMU's model of the cards does what they are told at once and shows any size;
this says nothing of a real card's timing or signal."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import tempfile
import time

from qemu_desktop_access_smoke import corner, go
from qemu_desktop_screens_smoke import ADAPTER, FIRST, READY, Guest, upright, whole

GPU = re.compile(r"WOLFOS_GPU screen=(\d) family=(\w+) memory=(\d+) engine=(\w+) beside=(\d) bus_master=0 dma=0\r?\n")
MODELS = {"rage128": "rage128p", "rv100": "rv100"}
# What each shows with 64 MiB: the Radeon's rows are at most 4080 pixels.
OFFERED = {"rage128": "fdf", "rv100": "7df"}


def ati(family, name="one", more=""):
    return f"ati-vga,id={name},model={MODELS[family]},vgamem_mb=64{more}"


def started(guest):
    ready = guest.wait(READY, seconds=180)
    guest.wait("WOLFOS_DESKTOP_VIEWPORT ")
    time.sleep(0.5)
    return ready


def close_monitor(guest):
    """WolfMonitor's numbers are each machine's own."""
    start = guest.mark()
    guest.press("alt", "tab")
    guest.press("alt", "f4")
    guest.wait("WOLFOS_DESKTOP_WINDOW app=3 state=closed", start)


def size(guest, wanted):
    start = guest.mark()
    guest.type(f"resolution {wanted}")
    row = guest.wait(FIRST, start)
    if row[2] != wanted:
        raise ValueError(f"asked for {wanted}: {row[0]}")
    guest.press("ret")
    guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
    return row.groups()


def button(guest, down):
    guest.qmp.run("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
    time.sleep(0.05)


def windows_key(guest, down):
    guest.qmp.run("input-send-event", events=[
        {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": "meta_l"}}}])
    time.sleep(0.05)


def differ(one, two, skip):
    """The first pixel from row `skip` on in which two captures differ, and
    how many do."""
    if one[:2] != two[:2]:
        raise ValueError(f"captures of {one[:2]} and {two[:2]}")
    width, a, b = one[0], one[2], two[2]
    first = skip * width * 3
    if a[first:] == b[first:]:
        return None
    wrong = [n for n in range(first, len(a), 3) if a[n:n + 3] != b[n:n + 3]]
    return (wrong[0] // 3 % width, wrong[0] // 3 // width), len(wrong)


def bus_master(guest):
    """What QEMU says of the first display's PCI command register."""
    for bus in guest.qmp.run("query-pci"):
        for device in bus["devices"]:
            if device["class_info"]["class"] == 0x0300:
                slot = device["slot"]
                # Configuration mechanism 1, as the guest's own reads. It may be
                # between two halves of one, asking after its other devices: it
                # stands still meanwhile, and finds the address it wrote.
                ask = lambda line: guest.qmp.run("human-monitor-command", **{"command-line": line})
                guest.qmp.run("stop")
                try:
                    own = int(ask("i /4 0xcf8").split("=")[1], 16)
                    ask(f"o /4 0xcf8 {0x80000000 | slot << 11 | 4:#x}")
                    command = int(ask("i /2 0xcfc").split("=")[1], 16)
                    ask(f"o /4 0xcf8 {own:#x}")
                finally:
                    guest.qmp.run("cont")
                return command
    raise ValueError("no display on the PCI bus")


def drag(guest, steps):
    """Move the focused window by `steps`, held by any part of it."""
    windows_key(guest, True)
    button(guest, True)
    for step in steps:
        guest.move(*step)
    button(guest, False)
    windows_key(guest, False)


def counts(guest):
    """What `gpu` in the terminal says, by way of the serial line."""
    start = guest.mark()
    guest.type("gpu")
    guest.wait("WOLFOS_DESKTOP_COMMAND name=gpu", start)
    row = guest.wait(r"WOLFOS_GPU_COUNTS screen=1 fills=(\d+) copies=(\d+) pixels=(\d+) resets=(\d+) shown=(\d+) untimed=(\d+) moved=(\d+)", start)
    return tuple(map(int, row.groups()))


def card(family):
    def run(iso, work):
        guest = Guest(iso, [ati(family)], work)
        plain = Guest(iso, ["VGA,id=one,vgamem_mb=64"], work)
        painted = Guest(iso, ["VGA,id=one,vgamem_mb=64"], work)
        try:
            started(guest)
            started(plain)
            gpu, adapter = GPU.search(guest.text), ADAPTER.search(guest.text)
            if not gpu or gpu.groups() != ("1", family, str(64 << 20), "2d", "1") or not adapter or adapter[3] != OFFERED[family]:
                raise ValueError(f"wrong card: {gpu and gpu[0]} {adapter and adapter[0]}")
            command = bus_master(guest)
            if command & 0x404 != 0x400:
                raise ValueError(f"the card may master the bus or interrupt: command {command:#x}")
            print(f"PASS: the {family}'s engine proved itself; its bus mastering and interrupt are off")

            # QEMU's EDID: 75 Hz for this size, a range, and nothing more.
            start = plain.mark()
            plain.type("gpu")
            can = plain.wait(r"WOLFOS_DESKTOP_SCREEN_CAN screen=1 millihertz=(\d+) range=(\d+)-(\d+) vrr=(\w+) hdr=(\d) used=0", start)
            if can.groups() != ("74994", "50", "125", "none", "0"):
                raise ValueError(f"the screen's EDID says otherwise: {can[0]}")
            print("PASS: the refresh rate and its range are the screen's own, and no HDR or VRR is made up")

            before = counts(guest)
            started(painted)
            both, every = (guest, plain), (guest, plain, painted)
            for one in every:
                close_monitor(one)
            start = painted.mark()
            painted.type("screens turn 1 180")
            painted.wait("turn=180", start)
            painted.press("ret")
            painted.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)

            def same(what, skip):
                shots = [one.capture("one") for one in both] + [upright(painted.capture("one"), 180)]
                for n, name in enumerate(("engine", "CPU")):
                    wrong = differ(shots[n], shots[2], skip)
                    if wrong:
                        raise ValueError(f"{what}: what the {name} moved is not what is painted there: {wrong}")
                print(f"PASS: {what}: what the engine moved, and what the CPU did, is what is painted there")

            for scale in (150, 100):
                for one in every:
                    # What only one of them was asked is gone from sight.
                    one.type("clear")
                    start = one.mark()
                    one.type(f"scale {scale}")
                    x, y = map(int, one.wait(rf"WOLFOS_DESKTOP_SCALE percent={scale} .* terminal=(\d+),(\d+)", start).groups())
                    one.type("settings")
                    one.wait("WOLFOS_DESKTOP_FOCUS window=4", start)
                    corner(one)
                    go(one, x + 30, y + 40)
                    start = one.mark()
                    drag(one, [(-40, 0)] * 9 + [(0, 30)] * 8 + [(35, -25)] * 14 + [(3, 1)] * 5 + [(-30, -20)] * 6)
                    one.wait("WOLFOS_DESKTOP_MOVED ", start)
                same(f"a window dragged at {scale}% over others and off the screen", 14 * scale // 100 + 1)
            for one in every:
                one.type("access magnify 200")
                corner(one, 2400)
                go(one, 700, 500)
                go(one, 100, 0)
                for _ in range(9):
                    one.move(-50, 20)
            # Too far down for the status bar and its clock to be seen.
            same("the magnifier following the pointer", 0)
            for one in every:
                one.type("access magnify 100")
            after = counts(guest)
            did = [b - a for a, b in zip(before, after)]
            if did[6] < 60 or did[1] < did[6] or after[3] or did[4] < 20:
                raise ValueError(f"the engine was hardly used, or reset: {did}")
            print(f"PASS: the engine copied {did[1]} times, {did[2] / 1e6:.0f} million pixels, "
                  f"{did[6]} times a whole window, for {did[4]} pictures, {did[5]} without a refresh")
            for one in both:
                one.type("scale auto")
                one.type("clear")
            for wanted in ("1920x1080", "640x480", "3840x2160", "1024x768"):
                rows = [size(one, wanted) for one in both]
                shots = [whole(one.capture("one"), row) for one, row in zip(both, rows)]
                # The status bar has the clock and the load.
                wrong = differ(*shots, 14 * int(rows[0][5]) // 100 + 1)
                if rows[0] != rows[1] or wrong:
                    raise ValueError(f"{wanted} is not what a standard VGA shows: {wrong}")
                print(f"PASS: {wanted} shows what the CPU paints on a standard VGA, pixel by pixel")

            start = guest.mark()
            guest.type("halt")
            guest.wait("WOLFOS_DESKTOP_HALT", start)
        except Exception:
            print(guest.text[-5000:])
            raise
        finally:
            guest.close()
            plain.close()
            painted.close()
    return run


def main():
    parts = {family: card(family) for family in MODELS}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    parser.add_argument("--part", choices=parts, action="append")
    args = parser.parse_args()
    if not args.iso.is_file():
        parser.error("ISO missing")
    with tempfile.TemporaryDirectory(prefix="wolfos-ati-") as work:
        try:
            def run(part):
                own = Path(work, part)
                own.mkdir()
                parts[part](args.iso, own)
            with ThreadPoolExecutor() as pool:
                list(pool.map(run, args.part or parts))
        except (OSError, ValueError, RuntimeError, TimeoutError) as error:
            print(f"FAIL: {error}")
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
