#!/usr/bin/env python3
"""QEMU acceptance for what is left when WolfOS stops itself (ADR-0526).

QEMU stays, and its memory with it, while the machine starts again:

1. the hardware says that it failed (a non-maskable interrupt, which nothing in
   WolfOS lets a person cause): the kernel says so on the screen, starts again
   by itself, and the desktop has the last log in a file and tells the person;
2. the third stop in a row is the last: the machine waits;
3. a machine that is reset while it runs finds the log of that start too, and
   the one before it is kept beside it;
4. after a stop in order nothing is said or written;
5. a machine whose firmware tables WolfOS refuses stops before the desktop, and
   the screen says so all the same (ADR-0602): here a second MADT.

This proves nothing about physical machines, whose firmware may clear or use
that memory.
"""
import argparse
import re
import sys
import tempfile
import time
from pathlib import Path

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from wolffs_image import Volume

DISK_BYTES = 64 << 20
NMI = "WOLFOS_EXCEPTION_NMI vector=2 "
SAVED = re.compile(r"^WOLFOS_LAST_LOG_SAVED stopped=([01]) bytes=(\d+) saved=1$", re.M)


class Machine(Desktop):
    """A desktop that QEMU lets start again."""

    def __init__(self, iso, root, devices):
        super().__init__(iso, root, [*devices, "-action", "reboot=reset"])

    def fail(self):
        self.qmp.execute("inject-nmi")

    def ready(self, since):
        """Wait for the desktop of the start that begins at `since`."""
        self.deadline = time.monotonic() + 150
        for line in self.READY:
            self.wait(line, since)

    def saved(self, since, stopped):
        """Wait until the start that begins at `since` has written the log of
        the one before, and its disk has it."""
        self.ready(since)
        self.wait(f"WOLFOS_LAST_LOG_SAVED stopped={stopped} ", since)
        self.wait("\r\n", self.output.index(b"WOLFOS_LAST_LOG_SAVED ", since))
        new = self.output[since:].decode(errors="replace").replace("\r", "")
        require(SAVED.search(new), "the log was not saved")
        time.sleep(3)
        return new

    def ground(self, picture):
        """How much of the screen has the colour of the last picture."""
        self.qmp.execute("screendump", filename=str(picture))
        data = picture.read_bytes()
        pixels = data[data.index(b"\n255\n") + 5:]
        return sum(pixels[at:at + 3] == b"\x10\x14\x1c" for at in range(0, len(pixels), 3)) * 3 / len(pixels)


class Early(Machine):
    """A machine that stops before the desktop."""

    READY = ("WOLFOS_ACPI_MADT_ERROR duplicate MADT\r\n", "WOLFOS_STOPPED in_a_row=1 restarting=1\r\n")


def early(iso):
    with tempfile.TemporaryDirectory(prefix="wolfos-stop-") as tmp:
        root = Path(tmp)
        # The body of a second interrupt controller table: the local APIC
        # address and flags, and no entries.
        body = root / "madt.bin"
        body.write_bytes(bytes([0x00, 0x00, 0xe0, 0xfe, 0x01, 0x00, 0x00, 0x00]))
        machine = Early(iso, root, ["-acpitable", f"sig=APIC,rev=3,oem_id=WOLFTS,data={body}"])
        try:
            time.sleep(1)
            share = machine.ground(root / "screen.ppm")
            require(share > 0.7, f"the screen shows something else: {share:.2f}")
            for count in (2, 3):
                machine.deadline = time.monotonic() + 150
                machine.wait(f"WOLFOS_STOPPED in_a_row={count} restarting={int(count < 3)}\r\n")
            end = len(machine.output)
            time.sleep(15)
            require(len(machine.output) == end, "it did not wait after the third stop")
            require(machine.ground(root / "screen.ppm") > 0.7, "the last stop's screen is gone")
            require("WOLFOS_DESKTOP_READY" not in machine.text(), "the desktop started")
        except Exception:
            print(machine.text()[-6000:], file=sys.stderr)
            raise
        finally:
            machine.stop()
    print("PASS: before the desktop: firmware tables refused, WolfOS said so on the screen, started again twice and waited", flush=True)


def require(what, why):
    if not what:
        raise ValueError(why)


def stops(iso, name, unit=None):
    """`unit`: the devices of a machine whose disk WolfOS uses."""
    with tempfile.TemporaryDirectory(prefix="wolfos-stop-") as tmp:
        root = Path(tmp)
        image = root / "disk.img"
        with image.open("wb") as file:
            file.truncate(DISK_BYTES)
        volume = Volume(image, root)
        volume.format()
        machine = Machine(iso, root, [*unit, *nvme(image)] if unit else [])
        try:
            require("WOLFOS_LAST_LOG kept=1 " in machine.text() and " last=unknown stops=0\r\n" in machine.text(), "the first start has a log")
            require("WOLFOS_LAST_LOG_SAVED" not in machine.text(), "the first start saved a log")
            for count in (1, 2):
                since = len(machine.output)
                machine.fail()
                machine.wait(f"WOLFOS_STOPPED in_a_row={count} restarting=1\r\n", since)
                time.sleep(1)
                share = machine.ground(root / "screen.ppm")
                require(share > 0.7, f"the screen shows something else: {share:.2f}")
                new = machine.saved(since, 1)
                require(NMI in new, "the reason was not said")
                require(f" last=stopped stops={count}\n" in new, "the start does not know of the stop")
            since = len(machine.output)
            machine.qmp.execute("system_reset")
            machine.saved(since, 0)
            # What was cut off did not stop itself: the count begins anew.
            for count in (1, 2, 3):
                since = len(machine.output)
                machine.fail()
                machine.wait(f"WOLFOS_STOPPED in_a_row={count} restarting={int(count < 3)}\r\n", since)
                if count < 3:
                    machine.saved(since, 1)
            end = len(machine.output)
            time.sleep(15)
            require(len(machine.output) == end, "it did not wait after the third stop")
            machine.qmp.execute("system_reset")
            machine.saved(end, 1)
            since = len(machine.output)
            machine.enter("reboot", "WOLFOS_ACPI_RESET ")
            machine.ready(since)
            require(b" last=ordered stops=0\r\n" in machine.output[since:], "an ordered end was not kept")
            time.sleep(3)
            require(b"WOLFOS_LAST_LOG_SAVED" not in machine.output[since:], "an ordered end was told of")
            machine.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            time.sleep(1)
        except Exception:
            print(machine.text()[-6000:], file=sys.stderr)
            raise
        finally:
            machine.stop()
        if unit:
            last, before = (volume.get(f"logs/{file}").decode() for file in ("last-stop.txt", "stop-before.txt"))
            for text in (last, before):
                require("WOLFOS_DESKTOP_READY " in text and NMI in text and "WOLFOS_STOPPED in_a_row=" in text, "a file lacks the log's end")
            require("in_a_row=3 restarting=0" in last and "in_a_row=2 restarting=1" in before, "the files are not of the last two stops")
    print(f"PASS: {name}: WolfOS said why it stopped, started again twice, waited after the third time, and told of its last logs", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    iso = parser.parse_args().iso.resolve()
    stops(iso, "behind an IOMMU", UNIT_DEVICE)
    stops(iso, "without one, with its files in memory")
    early(iso)
