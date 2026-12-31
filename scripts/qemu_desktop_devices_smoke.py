#!/usr/bin/env python3
"""A normal boot's own disk, network and sound (ADR-0473): the ISO everybody
starts, on machines whose devices it may use and on some where it may not.

1. Behind VT-d with an NVMe disk, an 82574L and an HDA controller: the blank
   disk is formatted, and while a tone plays a page is fetched and a sound
   recorded onto it; then the machine is powered off.
2. The same image on a SATA disk beside the network: the files are there; then
   the machine is restarted. Both times every device is let go first.
3. The machine of boot 1 with an AMD-Vi unit (ADR-0475): the files are there
   again, the recording is played and the machine is powered off.
4. The machine of boot 1 without a remapping unit: no device is touched.
5. The disk of boot 1 behind a PCIe root port (ADR-0608): the port is closed
   with the rest, its ACS controls are turned on and the path audited, and
   the disk is used, the port passing its requests on only while it is. Behind
   a root port without ACS, or beside a second NVMe disk, it is left out and
   never written.
6. The machine of boot 1 with firmware tables of another maker: the unit's
   own registers decide, not who made the tables, so the devices are used.

The image, the host's server and the host's recording decide, not only what
the kernel says. This proves nothing about physical devices."""
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import time

from amdvi_driver_proof import COMMON_FORBIDDEN
from e1000e_desktop_smoke import ONLINE, PAGE, Host, page
from protected_desktop_smoke import (
    AMD_CLOSED, AMD_UNIT, AMD_UNIT_DEVICE, ATTACHED, DEVICES, DISK_BYTES, FORBIDDEN, NETWORK, TONE, UNIT, UNIT_DEVICE, WAV_BYTES, Desktop, check_tone, nvme, require, sound)
from wolfaudio_iommu_smoke import sample

BELOW = re.compile(r"^WOLFOS_DEVICE_BELOW_PORT name=nvme bdf=([0-9a-f]{2}):00\.0 port=00:([0-9a-f]{2})\.0 acs=turned_on\r?$", re.M)
QUIET = re.compile(r"^WOLFOS_DEVICES_QUIET bus_masters_stopped=(\d+) bridges_closed=(\d+)\r?$", re.M)
CLOSED = re.compile(r"^WOLFOS_DEVICE_CLOSED name=(\w+) domain=(\d+) mappings_revoked=(\d+) detached=1 bus_master_left=0$")
UNIT_OFF = re.compile(r"^WOLFOS_DEVICES_OK served=(\d+) iotlb_queued=(\d+) iotlb_register=0 iec_queued=1 iqa_latched=[01] canary_intact=1 te=0 ir=0$")
ELSEWHERE = {
    "without a remapping unit": ([], "no_single_remapping_unit"),
}


def check_used(output: str, devices: tuple[str, ...], last: str, amd: bool = False) -> str | None:
    """`devices`, outermost first, were attached apart before the desktop and
    let go after it, and only then `last` was done to the machine; or what is
    wrong with that."""
    for marker in FORBIDDEN + ("WOLFOS_DEVICE_LEFT_OUT", "WOLFOS_DEVICES_NOT_USED", "_denied=1", "_FAIL "):
        if marker in output:
            return f"forbidden marker {marker}"
    lines = [line.rstrip("\r") for line in output.splitlines()]

    def at(pattern):
        return [(place, match) for place, line in enumerate(lines) if (match := re.match(pattern, line))]

    begun, attached, closed, off = at(AMD_UNIT if amd else UNIT), at(ATTACHED), at(CLOSED), at(AMD_CLOSED if amd else UNIT_OFF)
    ready, ended = at("WOLFOS_DESKTOP_READY "), at("WOLFOS_DESKTOP_HALT$")
    returned, left = at("WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 "), at(last)
    if any(len(once) != 1 for once in (begun, off, ready, ended, returned, left)):
        return "the unit, the desktop and the end were not there once each"
    if [match[1] for _, match in attached] != list(devices) or [match[1] for _, match in closed] != list(reversed(devices)):
        return f"attached {[match[0] for _, match in attached]}, closed {[match[0] for _, match in closed]}"
    frames = [DEVICES[name][0] for name in devices]
    if [int(match[6]) for _, match in attached] != list(range(1, len(devices) + 1)) or [int(match[8]) for _, match in attached] != frames:
        return "a device's domain or frames are not its own"
    if [int(match[3]) for _, match in closed] != frames[::-1] or (int(off[0][1][1]), int(off[0][1][2])) != (len(devices), 2 * sum(frames)):
        return "not every mapping was revoked"
    order = [place for step in (begun, attached, ready, ended, closed, off, returned, left) for place, _ in step]
    return None if order == sorted(order) else "evidence out of order"


def check_disk_left_out(output: str, reason: str) -> str | None:
    """The NVMe disk was left out for `reason` before anything was attached,
    the unit was set up and shut down, and the desktop ran and powered off."""
    for marker in FORBIDDEN + ("WOLFOS_DEVICE_ATTACHED name=nvme", "WOLFOS_DEVICE_FAULT", "_denied=1", "_FAIL "):
        if marker in output:
            return f"forbidden marker {marker}"
    lines = [line.rstrip("\r") for line in output.splitlines()]
    left = [place for place, line in enumerate(lines) if line == f"WOLFOS_DEVICE_LEFT_OUT name=nvme reason={reason}"]
    begun = [place for place, line in enumerate(lines) if UNIT.match(line)]
    off = [place for place, line in enumerate(lines) if UNIT_OFF.match(line)]
    ready = [place for place, line in enumerate(lines) if line.startswith("WOLFOS_DESKTOP_READY ")]
    if any(len(once) != 1 for once in (left, begun, off, ready)) or "WOLFOS_ACPI_POWEROFF " not in output:
        return "the disk, the unit and the desktop were not there once each"
    return None if left[0] < begun[0] < ready[0] < off[0] else "evidence out of order"


def check_left_alone(output: str, reason: str) -> str | None:
    """No device was touched, for this reason, and the desktop ran."""
    for marker in ("WOLFOS_DEVICE_", "WOLFOS_DEVICES_BEGIN", "WOLFOS_DEVICES_ERROR", "WOLFOS_DISK_FOUND", "WOLFOS_NET_ONLINE",
                   "WOLFOS_DESKTOP_ERROR", "WOLFOS_DESKTOP_UNAVAILABLE", *COMMON_FORBIDDEN):
        if marker in output:
            return f"forbidden marker {marker}"
    for needed in (f"WOLFOS_DEVICES_NOT_USED reason={reason}\r\n", "WOLFOS_DEVICES_NONE", "WOLFOS_DESKTOP_HALT"):
        if output.count(needed) != 1:
            return f"want one {needed.strip()}"
    return None


def leave(desktop: Desktop, command: str, last: str) -> str:
    """Type `command` and wait for QEMU itself to end."""
    desktop.enter(command, "WOLFOS_DESKTOP_HALT\r\n")
    desktop.wait(last)
    try:
        rest, _ = desktop.proc.communicate(timeout=20)
    except subprocess.TimeoutExpired as late:
        raise ValueError(f"the machine did not {command}") from late
    desktop.output += rest or b""
    return desktop.text()


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-devices-") as tmp, Host(page) as web:
        root = Path(tmp)
        image = root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))

        def boot(body, devices, environment=None) -> str:
            desktop = Desktop(iso, root, devices, environment)
            try:
                return body(desktop)
            except Exception:
                print(desktop.text()[-8000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        def everything(desktop):
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.wait(ONLINE)
            playing = desktop.start(f"play tone {TONE[0]} {TONE[1]}", allow=False)
            recording = desktop.start("record 500", allow=False)
            desktop.enter(f"mic allow {recording}", f"WOLFOS_AUDIO_MIC pid={recording} allowed=1\r\n")
            desktop.fetch(web.port)
            desktop.wait(f"WOLFOS_APP_SAVED pid={recording} path=data/record/last.wav bytes={WAV_BYTES}")
            desktop.ended("record", recording)
            desktop.ended("play", playing)
            return leave(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF ")

        audio, environment, sink = sound(root)
        whole = [*nvme(image), *NETWORK, *audio]
        output = boot(everything, [*UNIT_DEVICE, *whole], environment)
        require(check_used(output, ("nvme", "e1000e", "hda"), "WOLFOS_ACPI_POWEROFF "))
        check_tone(sink)
        written = image.read_bytes()
        fixture = struct.pack("<hh", *sample(20)) + struct.pack("<hh", *sample(21))
        if PAGE[:512] not in written or fixture not in written:
            raise ValueError("the page or the recording is not on the image")
        print("PASS: a normal boot saved a page and a recording on its disk while a tone played, let its devices go and powered off", flush=True)

        def again(desktop, command="reboot", last="WOLFOS_ACPI_RESET "):
            desktop.wait(ONLINE)
            desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            desktop.enter("cat data/record/last.wav", "WOLFOS_DESKTOP_COMMAND name=cat\r\n")
            desktop.fetch(web.port)
            return leave(desktop, command, last)

        sata = ["-drive", f"file={image},format=raw,if=none,id=disk", "-device", "ide-hd,drive=disk,bus=ide.0"]
        output = boot(again, [*UNIT_DEVICE, *sata, *NETWORK])
        require(check_used(output, ("ahci", "e1000e"), "WOLFOS_ACPI_RESET "))
        if "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk " not in output or "layout=us " not in output:
            raise ValueError("the volume of the first boot was not mounted")
        if [request for request, _ in web.received] != [b"GET /a/page HTTP/1.0\r\nHost: 10.0.2.2\r\n\r\n"] * 2:
            raise ValueError(f"the page was asked for as {web.received}")
        print("PASS: the same files on a SATA disk; the devices were let go before the restart", flush=True)

        def on_amd(desktop):
            desktop.enter("run play data/record/last.wav", "WOLFOS_APP_EXIT name=play ")
            return again(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF ")

        output = boot(on_amd, [*AMD_UNIT_DEVICE, *whole], environment)
        require(check_used(output, ("nvme", "e1000e", "hda"), "WOLFOS_ACPI_POWEROFF ", amd=True))
        if "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk " not in output or len(web.received) != 3:
            raise ValueError("the volume was not mounted or the page not fetched behind AMD-Vi")
        print("PASS: the same machine behind AMD-Vi used its disk, network and sound and let them go", flush=True)

        before = image.read_bytes()
        for what, (machine, reason) in ELSEWHERE.items():
            output = boot(lambda desktop: desktop.halt("WOLFOS_DEVICES_NONE"), [*machine, *whole], environment)
            require(check_left_alone(output, reason))
            if image.read_bytes() != before:
                raise ValueError(f"{what} a disk was written")
            print(f"PASS: {what} no device was touched and the desktop ran", flush=True)

        port = ["-device", "pcie-root-port,id=bridge,chassis=1"]
        behind = ["-drive", f"file={image},format=raw,if=none,id=behind", "-device", "nvme,serial=BEHIND,drive=behind,bus=bridge"]
        output = boot(lambda desktop: again(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF "), [*UNIT_DEVICE, *port, *behind, *NETWORK, *audio], environment)
        require(check_used(output, ("nvme", "e1000e", "hda"), "WOLFOS_ACPI_POWEROFF "))
        below = BELOW.findall(output)
        if len(below) != 1 or below[0][0] == "00":
            raise ValueError(f"the disk was not proven alone below its root port: {below}")
        quiet = QUIET.findall(output)
        if len(quiet) != 1 or quiet[0][1] != "1":
            raise ValueError(f"the root port was not closed first: {quiet}")
        if "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk " not in output:
            raise ValueError("the volume was not mounted from the disk behind the root port")
        print("PASS: behind a root port whose ACS controls it turned on, the disk of boot 1 was used and let go", flush=True)

        def online(desktop):
            desktop.wait(ONLINE)
            return leave(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF ")

        before = image.read_bytes()
        bare = ["-device", "pcie-root-port,id=bridge,chassis=1,disable-acs=on"]
        second = root / "second.img"
        second.write_bytes(bytes(DISK_BYTES))
        beside = [*port, *behind, "-drive", f"file={second},format=raw,if=none,id=second", "-device", "nvme,serial=SECOND,drive=second"]
        for what, machine, reason in (
            ("behind a root port without ACS", [*bare, *behind], "root_port_without_acs"),
            ("beside a second NVMe disk", beside, "several_of_this_kind"),
        ):
            output = boot(online, [*UNIT_DEVICE, *machine, *NETWORK, *audio], environment)
            require(check_disk_left_out(output, reason))
            if image.read_bytes() != before or second.read_bytes() != bytes(DISK_BYTES):
                raise ValueError(f"{what} a disk was written")
            print(f"PASS: {what} the disk was left out and not written, and the desktop ran", flush=True)

        maker = ["-machine", "x-oem-id=WOLFPC"]
        output = boot(lambda desktop: again(desktop, "poweroff", "WOLFOS_ACPI_POWEROFF "), [*UNIT_DEVICE, *maker, *whole], environment)
        require(check_used(output, ("nvme", "e1000e", "hda"), "WOLFOS_ACPI_POWEROFF "))
        if not re.search(r"(?m)^WOLFOS_ACPI_RSDP_OK revision=\d+ oem=WOLFPC ", output):
            raise ValueError("the firmware tables were not another maker's")
        print("PASS: with another maker's firmware tables the unit's own registers decided and the devices were used", flush=True)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_devices_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
