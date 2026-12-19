#!/usr/bin/env python3
"""QEMU proof of the native PCI Express slot service (ADR-0302).

The machine has q35's ACPI bridge hot-plug off, so its DSDT `_OSC`
grants native hot-plug and the kernel commits it (ADR-0301). Two root
ports have slots: 00:10.0 with an EDU at boot, 00:11.0 empty.

Once the kernel reports its slots ready, QMP `device_add` puts an EDU
into the empty slot, which QEMU announces with Presence Detect Changed
and an attention-button press. The kernel must wait out the five-second
cancel window, power the slot, and read the EDU's ID. QMP `device_del`
then presses the button again; the kernel must wait out the window, find
the EDU unable to master the bus, power the slot off, and prove the
removal (ADR-0239) once QEMU has detached it. QEMU's DEVICE_DELETED
event must name the device, and QMP query-pci, asked while the kernel
is still servicing its slots, must no longer list it.

This is emulator evidence only. It says nothing about any physical
hot-plug controller.
"""
from __future__ import annotations

import json
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

EDU_ID = "0x11e81234"
ADD_SLOT = "00:11.0"
OSC_NATIVE = (
    "WOLFOS_ACPI_OSC bridge=\\_SB_.PCI0 seg=0 buses=0-255 query=1 support=0x11 requested=0x11"
    " status=0x1 granted=0x11 native_hotplug=1 commit_status=0x0 commit_granted=0x11 committed=1"
)
SLOTS = {"00:10.0": "On", "00:11.0": "Off"}
EVENT = re.compile(r"^WOLFOS_PCIE_HOTPLUG bdf=([0-9a-f:.]+) event=([\w:]+)(?: id=(0x[0-9a-f]+))? t_ms=(\d+)$")
SLOT = re.compile(r"^WOLFOS_PCIE_HOTPLUG_SLOT bdf=([0-9a-f:.]+) secondary=(\d+) state=(On|Off)$")
DONE = re.compile(
    r"^WOLFOS_PCIE_HOTPLUG done slots=(\d+) added=(\d+) removed=(\d+) cycled=([01]) clock=([01])"
    r" t_ms=(\d+) slot_written=(\d+)$"
)
FAULTS = {"AddFailed", "RemoveRefused", "Surprise", "InsertAbandoned", "Cancelled", "PoweredOff"}
WINDOW_MS = 5000
DEVICES = [
    "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off",
    "-device", "pcie-root-port,id=rp0,chassis=1,slot=1,addr=0x10",
    "-device", "edu,bus=rp0,addr=0,id=boot0",
    "-device", "pcie-root-port,id=rp1,chassis=2,slot=2,addr=0x11",
]


def device_listed(pci: list, qdev_id: str) -> bool:
    """Whether QMP query-pci still lists a device with this id."""
    def walk(devices: list) -> bool:
        for device in devices:
            if device.get("qdev_id") == qdev_id:
                return True
            bridge = device.get("pci_bridge", {})
            if walk(bridge.get("devices", [])):
                return True
        return False
    return any(walk(bus.get("devices", [])) for bus in pci)


def validate(output: str, events: list[dict], code: int, listed_after: bool | None = False) -> list[str]:
    """Every check that failed, by name; empty when the proof holds."""
    lines = [line.strip() for line in output.splitlines()]
    failed = []
    if "WOLFOS_BOOT_OK" not in output:
        failed.append("boot")
    if OSC_NATIVE not in lines:
        failed.append("osc_committed")
    slots = {m.group(1): m.group(3) for m in map(SLOT.match, lines) if m}
    if slots != SLOTS:
        failed.append(f"slots={slots}")
    if "WOLFOS_PCIE_HOTPLUG ready slots=2" not in lines:
        failed.append("ready")
    unparsed = [line for line in lines if line.startswith("WOLFOS_PCIE_HOTPLUG bdf=") and not EVENT.match(line)]
    if unparsed or any(line.startswith(("WOLFOS_PCIE_HOTPLUG_ERROR", "WOLFOS_PCIE_HOTPLUG refused")) for line in lines):
        failed.append(f"unexpected={unparsed}")
    seen = [m.groups() for m in map(EVENT.match, lines) if m]
    if any(event in FAULTS or event.startswith("Stopped") for _, event, _, _ in seen):
        failed.append(f"fault_events={seen}")
    on_slot = [(event, ident, int(t)) for bdf, event, ident, t in seen if bdf == ADD_SLOT]
    order = [event for event, _, _ in on_slot]
    if order != ["InsertRequested", "Added", "RemoveRequested", "Removed"]:
        failed.append(f"order={order}")
    else:
        times = {event: t for event, _, t in on_slot}
        if dict((event, ident) for event, ident, _ in on_slot)["Added"] != EDU_ID:
            failed.append("added_id")
        if times["Added"] - times["InsertRequested"] < WINDOW_MS:
            failed.append("insert_window")
        if times["Removed"] - times["RemoveRequested"] < WINDOW_MS:
            failed.append("remove_window")
    if any(bdf != ADD_SLOT for bdf, _, _, _ in seen):
        failed.append("other_slot_touched")
    done = [m.groups() for m in map(DONE.match, lines) if m]
    if len(done) != 1:
        failed.append("done")
    else:
        slots_n, added, removed, cycled, clock, _, written = done[0]
        if (slots_n, added, removed, cycled, clock) != ("2", "1", "1", "1", "1") or int(written) == 0:
            failed.append(f"done={done[0]}")
    deleted = [e for e in events if e.get("event") == "DEVICE_DELETED" and e.get("data", {}).get("device") == "hp0"]
    if len(deleted) != 1:
        failed.append("device_deleted")
    if listed_after is not False:
        failed.append(f"query_pci_after_removal={listed_after}")
    if code != 33:
        failed.append(f"exit={code}")
    return failed


class Qmp:
    def __init__(self, path: pathlib.Path, deadline: float):
        while True:
            try:
                self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                self.sock.connect(str(path))
                break
            except (FileNotFoundError, ConnectionRefusedError):
                self.sock.close()
                if time.monotonic() > deadline:
                    raise TimeoutError("QMP socket never appeared")
                time.sleep(0.05)
        self.sock.settimeout(5)
        self.stream = self.sock.makefile("rwb")
        self.events: list[dict] = []
        json.loads(self.stream.readline())
        self.execute("qmp_capabilities")

    def execute(self, command: str, arguments: dict | None = None) -> dict:
        message = {"execute": command}
        if arguments:
            message["arguments"] = arguments
        self.stream.write(json.dumps(message).encode() + b"\n")
        self.stream.flush()
        while True:
            reply = json.loads(self.stream.readline())
            if "event" in reply:
                self.events.append(reply)
                continue
            if "error" in reply:
                raise RuntimeError(f"QMP {command}: {reply['error']}")
            return reply

    def drain(self, deadline: float) -> None:
        """Collect events until QEMU closes the socket or the deadline."""
        self.sock.settimeout(max(1.0, deadline - time.monotonic()))
        try:
            while line := self.stream.readline():
                reply = json.loads(line)
                if "event" in reply:
                    self.events.append(reply)
        except (OSError, socket.timeout, ValueError):
            pass


def wait_for(log: pathlib.Path, text: str, deadline: float) -> bool:
    while time.monotonic() < deadline:
        if log.exists() and text in log.read_text(errors="replace"):
            return True
        time.sleep(0.1)
    return False


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pcie_hotplug_smoke.py path/to/wolfos-pcie-hotplug.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    if shutil.which("qemu-system-x86_64") is None:
        print("FAIL: qemu-system-x86_64 missing")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-pcie-hotplug-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        qmp_path = pathlib.Path(tmp) / "qmp.sock"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-vga", "std", *DEVICES,
            "-cdrom", str(iso), "-boot", "d", "-serial", f"file:{log}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-qmp", f"unix:{qmp_path},server=on,wait=on",
        ]
        process = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 90
        problem = None
        qmp = None
        listed_after = None
        try:
            qmp = Qmp(qmp_path, deadline)
            if not wait_for(log, "WOLFOS_PCIE_HOTPLUG ready slots=", deadline):
                problem = "the kernel never reported its slots ready"
            else:
                qmp.execute("device_add", {"driver": "edu", "bus": "rp1", "id": "hp0"})
                if not wait_for(log, f"bdf={ADD_SLOT} event=Added", deadline):
                    problem = "the hot-added EDU was never reported"
                else:
                    qmp.execute("device_del", {"id": "hp0"})
                    # The kernel keeps servicing its slots for a second
                    # after the removal, so QEMU is still up to answer.
                    if wait_for(log, f"bdf={ADD_SLOT} event=Removed", deadline):
                        listed_after = device_listed(qmp.execute("query-pci")["return"], "hp0")
            qmp.drain(deadline)
            _, stderr = process.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except (TimeoutError, socket.timeout, subprocess.TimeoutExpired, RuntimeError, OSError) as error:
            problem = f"{problem or ''} {error}".strip()
            process.kill()
            _, stderr = process.communicate()
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        events = qmp.events if qmp else []
        for event in events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        failed = validate(output, events, process.returncode, listed_after)
        if problem:
            failed.insert(0, problem)
        if failed:
            print(stderr.decode(errors="replace"))
            print(f"FAIL: {failed}")
            return 1
    print("PASS: under the committed _OSC grant the kernel serviced q35's native slots: a hot-added EDU"
          " was powered on and identified only after the five-second cancel window, and a removal"
          " request powered the slot off only after the window, with the EDU unable to master the bus;"
          " removal was proven from the slot and link registers once QEMU detached the device"
          " (QEMU only; no physical hot-plug hardware).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
