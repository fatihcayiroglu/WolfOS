#!/usr/bin/env python3
"""QEMU acceptance for the desktop's sleep in S3 (ADR-0506).

QEMU resets every device and processor when it suspends, and SeaBIOS jumps to
the vector WolfOS left in the FACS once it is woken. So whatever works after
it was brought back by WolfOS:

1. a USB keyboard, an NVMe disk, an 82574L and an HDA controller behind VT-d,
   and again behind AMD-Vi: a program goes on, a
   page is fetched into a file, a tone is heard sample for sample and the
   volume is sound, after each of two sleeps;
2. desktops of 1, 2, 4, 8 and 16 processors with a program on each: every
   processor is back and every program goes on;
3. a disk that was written to by someone else while the machine slept is not
   written to by WolfOS any more;
4. a laptop's lid that was told to put the machine to sleep does so, once, and
   it wakes at a key; a wake with the power button's bit set does not switch it off;
5. where the firmware has no S3, or where there is a PCI bridge, the machine
   says so and goes on.

This proves nothing about physical machines, where WolfOS refuses to sleep.
"""
import argparse
import os
import re
import select
import sys
import tempfile
import time
from pathlib import Path

from e1000e_desktop_smoke import ONLINE, PAGE, Host, page
from protected_desktop_smoke import (AMD_UNIT_DEVICE, ATTACHED, DISK_BYTES, FORBIDDEN, NETWORK, TONE, UNIT_DEVICE, USB,
                                     Desktop, nvme, sound)
from qemu_desktop_sensors_smoke import SHUT, TABLE
from qemu_wolfaudio_play_smoke import mono, sounds, tone, trimmed

SLEEPING = re.compile(r"^WOLFOS_SLEEPING state=s3 pci=(\d+) processors_stopped=(\d+) vector=0x[0-9a-f]+ trampoline_bytes=\d+$")
AWAKE = re.compile(r"^WOLFOS_AWAKE pci_restored=(\d+)/(\d+) pm_restored=1 pm1_status=0x[0-9a-f]{4}$")
WOKEN = re.compile(r"^WOLFOS_WOKEN by_button=([01]) processors_lost=0$")
DESKTOP = re.compile(r"^WOLFOS_DESKTOP_AWAKE slept=1 programs=(\d+) screens=1 keyboard=1 mouse=1 disk_same=([01])$")
CORE = re.compile(r"^WOLFOS_SMP_CORE cpu=(\d+) state=(\w+) queue=(\d+) busy=(\d+) waiting=\d+$")
BUSY_LEAST = 80


def check_sleeps(output, times, cpus, programs, devices=(), same=1):
    """What the kernel said of `times` sleeps with `programs` programs, or
    what is wrong with it."""
    lines = [line.rstrip("\r") for line in output.splitlines()]
    for marker in FORBIDDEN + ("WOLFOS_SLEEP_FAILED", "WOLFOS_SLEEP_REFUSED", "WOLFOS_USB_TROUBLE"):
        if marker in output and not (marker == "WOLFOS_DISK_FAILED" and not same):
            return f"forbidden marker {marker}"
    found = {}
    for name, pattern in (("sleeping", SLEEPING), ("awake", AWAKE), ("woken", WOKEN), ("desktop", DESKTOP)):
        found[name] = [(at, match) for at, line in enumerate(lines) if (match := pattern.match(line))]
        if len(found[name]) != times:
            return f"{name}: {len(found[name])} times, want {times}"
    before = 0
    for turn in range(times):
        places = [found[name][turn][0] for name in ("sleeping", "awake", "woken", "desktop")]
        if places != sorted(places) or places[0] < before:
            return "evidence out of order"
        pci, stopped = map(int, found["sleeping"][turn][1].groups())
        if stopped != cpus - 1:
            return f"{stopped} processors were stopped, want {cpus - 1}"
        if not pci or set(map(int, found["awake"][turn][1].groups())) != {pci}:
            return f"PCI functions: {found['awake'][turn][1][0]}"
        if int(found["desktop"][turn][1][1]) != programs or int(found["desktop"][turn][1][2]) != same:
            return f"after sleep {turn + 1}: {found['desktop'][turn][1][0]}, want {programs} programs"
        if devices:
            # All are let go of before it sleeps, and attached anew after.
            closed = [line.split()[1][5:] for line in lines[before:places[0]] if line.startswith("WOLFOS_DEVICE_CLOSED ")]
            attached = [match[1] for line in lines[places[2]:places[3]] if (match := ATTACHED.match(line))]
            if closed != list(reversed(devices)) or attached != list(devices):
                return f"sleep {turn + 1}: let go of {closed}, attached {attached}, want {list(devices)}"
            returned = [line for line in lines[before:places[0]] if line.startswith("WOLFOS_DEVICES_RETURNED ")]
            if len(returned) != 1 or " unit_unmapped=1 " not in returned[0]:
                return f"sleep {turn + 1}: the unit was not let go of: {returned}"
        before = places[3]
    for line in lines:
        if line.startswith("WOLFOS_APP_EXIT ") and not line.endswith("pmm_no_leak=1"):
            return f"a program leaked frames: {line}"
    return None


def check_cores(rows, cpus):
    """Every processor is there, and those with a program work on it."""
    cores = {int(m[1]): (m[2], int(m[3]), int(m[4])) for row in rows if (m := CORE.match(row))}
    if sorted(cores) != list(range(cpus)):
        return f"processors {sorted(cores)} of {cpus}"
    for cpu in range(1, cpus):
        state, queue, busy = cores[cpu]
        if state != "online" or queue and busy < BUSY_LEAST:
            return f"CPU {cpu} is {state}, {busy}% busy with {queue} programs"
    if cpus > 1 and not any(queue for _, queue, _ in cores.values()):
        return "no program on any processor"
    return None


class Sleeper(Desktop):
    def asleep(self):
        while self.qmp.execute("query-status")["status"] != "suspended":
            if time.monotonic() > self.deadline or self.proc.poll() is not None:
                raise TimeoutError("the machine did not sleep")
            time.sleep(0.1)

    def hear(self, seconds):
        """All the guest says for so long."""
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            if select.select([self.proc.stdout], [], [], left)[0]:
                self.output.extend(os.read(self.proc.stdout.fileno(), 4096))

    def nap(self, wake=None, meanwhile=lambda: None):
        """Send the machine to sleep and wake it; where its log was."""
        start = self.enter("sleep", "WOLFOS_DESKTOP_COMMAND name=sleep\r\n")
        self.asleep()
        # A processor that still ran would say something now.
        self.hear(0.5)
        length = len(self.output)
        self.hear(1)
        if len(self.output) != length:
            raise ValueError("something ran while the machine slept")
        meanwhile()
        (wake or (lambda: self.qmp.execute("system_wakeup")))()
        self.wait("WOLFOS_DESKTOP_AWAKE ", start)
        self.wait("\r\n", self.output.index(b"WOLFOS_DESKTOP_AWAKE ", start))
        return start


def run(iso, root, name, devices, body, environment=None, seconds=240):
    desktop = Sleeper(iso, root, devices, environment)
    desktop.deadline = time.monotonic() + seconds
    try:
        body(desktop)
        text = desktop.text()
    except Exception:
        print(desktop.text()[-9000:], file=sys.stderr)
        raise
    finally:
        desktop.stop()
    print(f"--- {name} ---\n{text}", flush=True)
    return text


def require(problem):
    if problem:
        raise ValueError(problem)


def with_devices(iso, unit, name):
    with tempfile.TemporaryDirectory(prefix="wolfos-sleep-") as folder, Host(page) as web:
        root = Path(folder)
        image = root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        audio, environment, sink = sound(root)

        def body(desktop):
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            desktop.wait(ONLINE)
            for _ in range(2):
                spin = desktop.start("spin", allow=False)
                start = desktop.nap()
                desktop.wait("WOLFOS_NET_LINK up=1", start)
                desktop.fetch(web.port)
                # It would share the other processor with what plays.
                desktop.kill("spin", spin)
                desktop.enter("run play tone {} {}".format(*TONE), "WOLFOS_APP_EXIT name=play ")
                desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            desktop.halt()

        output = run(iso, root, name, [*unit, *USB, *nvme(image), *NETWORK, *audio], body, environment)
        require(check_sleeps(output, 2, 2, 1, ("xhci", "nvme", "e1000e", "hda")))
        if [request for request, _ in web.received] != [b"GET /a/page HTTP/1.0\r\nHost: 10.0.2.2\r\n\r\n"] * 2:
            raise ValueError(f"the page was asked for as {web.received}")
        heard = sounds(sink.read_bytes()[:sink.stat().st_size // 4 * 4])
        expected, _ = trimmed(tone(*TONE))
        if [mono(one) for one in heard] != [expected] * 2:
            raise ValueError(f"heard {[len(one) for one in heard]} frames, want {len(expected)} twice")
        if PAGE[:512] not in image.read_bytes():
            raise ValueError("the page is not on the disk")
    print(f"PASS: {name}: a program, the disk, the network, the sound and a USB keyboard went on after two sleeps", flush=True)


def processors(iso, cpus):
    programs = min(max(cpus - 1, 1), 5)

    def body(desktop):
        desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        for _ in range(programs):
            desktop.start("spin", allow=False)
        for _ in range(2):
            desktop.nap()
            time.sleep(4)
            start = desktop.enter("smp", "WOLFOS_DESKTOP_COMMAND name=smp\r\n")
            desktop.wait("WOLFOS_SMP_REPORT ", start)
            desktop.hear(0.5)
            require(check_cores(desktop.output[start:].decode(errors="replace").replace("\r", "").splitlines(), cpus))
        for pid in range(1, programs + 1):
            desktop.kill("spin", pid)
        desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")

    with tempfile.TemporaryDirectory(prefix="wolfos-sleep-") as folder:
        # QEMU takes the last count it is given.
        output = run(iso, Path(folder), f"{cpus} processors", ["-smp", str(cpus)], body)
    require(check_sleeps(output, 2, cpus, programs))
    print(f"PASS: {cpus} processors and {programs} programs went on after two sleeps", flush=True)


def changed_disk(iso):
    """Someone else writes to the volume meanwhile: its superblock's
    generation is another one."""
    with tempfile.TemporaryDirectory(prefix="wolfos-sleep-") as folder:
        root = Path(folder)
        image = root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        written = []

        def change():
            with image.open("r+b") as disk:
                disk.seek(8)
                byte = disk.read(1)
                disk.seek(8)
                disk.write(bytes([byte[0] ^ 0xff]))
            written.append(image.read_bytes())

        def body(desktop):
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            start = desktop.nap(meanwhile=change)
            desktop.wait("WOLFOS_DISK_FAILED reason=changed_or_gone_while_asleep\r\n", start)
            desktop.enter("mkdir a", "WOLFOS_DESKTOP_COMMAND name=mkdir\r\n")
            time.sleep(1)
            desktop.halt()

        output = run(iso, root, "a disk changed meanwhile", [*UNIT_DEVICE, *nvme(image)], body)
        require(check_sleeps(output, 1, 2, 0, ("nvme",), same=0))
        if image.read_bytes() != written[0]:
            raise ValueError("a volume that was not the one in memory was written to")
    print("PASS: a disk someone else wrote to meanwhile is not written to", flush=True)


def lid(iso):
    with tempfile.TemporaryDirectory(prefix="wolfos-sleep-") as folder:
        root = Path(folder)
        table = root / "laptop.aml"
        table.write_bytes(bytes.fromhex(TABLE.read_text())[36:])

        def put(desktop, *values):
            for port, value in enumerate(values, 0xe0):
                desktop.qmp.execute("human-monitor-command", **{"command-line": f"o /b {port:#x} {value:#x}"})

        def body(desktop):
            put(desktop, 57, 0, 41, 23)
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("power lid sleep", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.wait("WOLFOS_SENSORS_READ charge=Some((57, ")
            start = len(desktop.output)
            put(desktop, 57, SHUT, 41, 23)
            desktop.asleep()
            desktop.qmp.execute("system_wakeup")
            desktop.wait("WOLFOS_DESKTOP_AWAKE ", start)
            # Still closed: once is enough.
            time.sleep(12)
            if desktop.qmp.execute("query-status")["status"] != "running":
                raise ValueError("the machine went back to sleep under a closed lid")
            put(desktop, 57, 0, 41, 23)
            desktop.wait("lid_open=Some(true)", desktop.output.rindex(b"lid_open=Some(false)"))
            # By a key, then as by the power button, whose bit QEMU sets when
            # it is told to wake: a machine that is on is switched off by it.
            desktop.nap(lambda: desktop.qmp.keys("spc"))
            desktop.nap()
            time.sleep(3)
            desktop.enter("mem", "WOLFOS_DESKTOP_COMMAND name=mem\r\n")
            desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")

        output = run(iso, root, "a laptop's lid", [
            "-device", "pc-testdev", "-acpitable", f"sig=SSDT,rev=2,oem_id=WOLFOS,oem_table_id=LAPTOP,data={table}"], body)
    require(check_sleeps(output, 3, 2, 0))
    print("PASS: a closed lid sent the machine to sleep once; a key woke it, and the power button's bit did not switch it off", flush=True)


def refused(iso):
    def body(desktop):
        desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        desktop.enter("sleep", "WOLFOS_DESKTOP_COMMAND name=sleep\r\n")
        time.sleep(3)
        if desktop.qmp.execute("query-status")["status"] != "running":
            raise ValueError("a machine that can't went to sleep")
        desktop.enter("mem", "WOLFOS_DESKTOP_COMMAND name=mem\r\n")
        desktop.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")

    for name, devices, why in (("no S3", ["-global", "ICH9-LPC.disable_s3=1"], "no_s3"),
                               ("a PCI bridge", ["-device", "pcie-root-port,id=bridge"], "pci_bridge")):
        with tempfile.TemporaryDirectory(prefix="wolfos-sleep-") as folder:
            output = run(iso, Path(folder), name, devices, body)
        if f"WOLFOS_SLEEP_UNAVAILABLE reason={why}\r\n" not in output or "WOLFOS_SLEEPING" in output:
            raise ValueError(f"{name}: the machine did not refuse to sleep")
    print("PASS: without S3, or with a PCI bridge, the machine does not sleep and goes on", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso", type=Path)
    parser.add_argument("--only", choices=("vtd", "amdvi", "cpus", "disk", "lid", "refused"))
    parser.add_argument("--cpus", default="1,2,4,8,16")
    arguments = parser.parse_args()
    iso = arguments.iso
    tests = {
        "refused": lambda: refused(iso), "disk": lambda: changed_disk(iso), "lid": lambda: lid(iso),
        "cpus": lambda: [processors(iso, int(cpus)) for cpus in arguments.cpus.split(",")],
        "vtd": lambda: with_devices(iso, UNIT_DEVICE, "behind VT-d"),
        "amdvi": lambda: with_devices(iso, AMD_UNIT_DEVICE, "behind AMD-Vi"),
    }
    try:
        for name, test in tests.items():
            if arguments.only in (None, name):
                test()
    except (RuntimeError, TimeoutError, OSError, ValueError) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
