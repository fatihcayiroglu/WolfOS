#!/usr/bin/env python3
"""WolfDesktop with its disk, network and sound at once, each device behind
VT-d or AMD-Vi in a domain of its own (ADR-0435, ADR-0475).

One 8 MiB image goes through seven boots of the same ISO, typed at over QMP:

1. a USB keyboard, an NVMe disk, an 82574L and an HDA controller: typed on
   that keyboard, the blank disk is formatted, then a page is fetched from
   this host and a sound recorded, both into files, while a tone plays; after `halt` each device, still running, is
   refused RAM outside its domain, another device's address and a revoked
   buffer;
2. the same image on a SATA disk with a network and no sound: every file is
   there and the page is fetched again;
3. the machine of boot 1 without a remapping unit: no device is touched and
   the desktop runs without them;
4. a SATA controller without a disk and a codec no driver knows: both are
   attached, refused by their drivers and detached, and the desktop runs;
5. the machine of boot 1 with an AMD-Vi unit instead: the files are there,
   the page is fetched and the recording played, and the same writes are
   refused. QEMU's unit records none of them, so the memory they were aimed
   at is what shows it.
6. and 7. an NVMe and a SATA disk that take two writes a second: a
   recording is saved and a page fetched while a tone plays, not a sample of
   it is lost (ADR-0467), and the disk is still at the saves when the network
   is done (ADR-0471).

The image, the host's server and the host's recording decide, not only what
the kernel says. This proves nothing about physical devices.
"""
from pathlib import Path
import os
import re
import struct
import subprocess
import sys
import tempfile
import time

from amdvi_driver_proof import COMMON_FORBIDDEN
from e1000e_desktop_smoke import ONLINE, PAGE, Desktop as NetDesktop, Host, page
from qemu_desktop_session_smoke import Qmp
from qemu_virtio_net_smoke import GUEST_MAC, mac_text
from qemu_wolfaudio_play_smoke import mono, sounds, tone, trimmed
from wolfaudio_iommu_smoke import sample

DISK_BYTES = 8 << 20
SECTORS = DISK_BYTES // 512
IOVA_BASE = 0x40_0000_0000
IOVA_STEP = 1 << 30
WAV_BYTES = 4044
TONE = (440, 4000)  # Hz, ms
# Half a second for each command, which writes up to 8 blocks: saving
# one file takes far longer than the sound that is ever queued.
SLOW = ",throttling.iops-write=2"
# name: frames in all, read-only, write-only and both
DEVICES = {"xhci": (133, 41, 84, 8), "nvme": (14, 5, 8, 1), "ahci": (12, 4, 6, 2), "e1000e": (14, 2, 10, 2), "hda": (15, 8, 7, 0)}
ATTACHED = re.compile(
    r"^WOLFOS_DEVICE_ATTACHED name=(\w+) bdf=([0-9a-f]{2}):([0-9a-f]{2})\.([0-7]) sid=0x([0-9a-f]{4}) domain=(\d+) iova_base=0x([0-9a-f]+) "
    r"mapped=(\d+) read_only=(\d+) write_only=(\d+) read_write=(\d+) isolation=111111 permits=1$")
SERVED = re.compile(
    r"^WOLFOS_DEVICE_OK name=(\w+) domain=(\d+) unmapped_denied=1 neighbour_denied=([01]) revoked_denied=1 "
    r"overflow=[01] read_after_fault=1 mappings_revoked=(\d+) detached=1 bus_master_left=0 records=(\d+)$")
UNIT = re.compile(
    r"^WOLFOS_DEVICES_BEGIN unit=0x[0-9a-f]+ version=0x[0-9a-f]+ cap=0x[0-9a-f]+ ecap=0x[0-9a-f]+ mgaw=\d+ "
    r"fault_records=[1-9]\d* bus_masters_stopped=\d+ attached=0 te=1 ir=1$")
CLOSED = re.compile(
    r"^WOLFOS_DEVICES_OK served=(\d+) iotlb_queued=(\d+) iotlb_register=0 iec_queued=1 iqa_latched=[01] canary_intact=1 te=0 ir=0$")
AMD_UNIT = re.compile(
    r"^WOLFOS_DEVICES_BEGIN unit=0x[0-9a-f]+ family=amdvi efr=0x[0-9a-f]+ covered=256 blocked=256 "
    r"bus_masters_stopped=\d+ attached=0 te=1 ir=1$")
AMD_CLOSED = re.compile(r"^WOLFOS_DEVICES_OK served=(\d+) family=amdvi domain_flushes=(\d+) canary_intact=1 te=0 ir=0$")
STACK = re.compile(r"^WOLFOS_DESKTOP_STACK deepest_kib=(\d+) of=(\d+)$")
# What the deepest calls of a desktop with all its devices must leave free.
SPARE_KIB = 96
FORBIDDEN = ("WOLFOS_DEVICES_ERROR", "WOLFOS_DEVICE_FAULT", "WOLFOS_DEVICE_NOT_ISOLATED", "WOLFOS_DISK_FAILED",
             "WOLFOS_NET_DEVICE_FAILED", "WOLFOS_AUDIO_DEVICE_FAILED", "WOLFOS_DESKTOP_ERROR",
             "WOLFOS_DESKTOP_UNAVAILABLE", "name=disk_check_damaged") + COMMON_FORBIDDEN


def check_common(output: str, lines: list[str]) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    returned = [line for line in lines if line.startswith("WOLFOS_DEVICES_RETURNED ")]
    if len(returned) != 1 or not returned[0].startswith("WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 "):
        return f"frames: {returned}"
    for row in lines:
        if row.startswith("WOLFOS_APP_EXIT ") and not row.endswith("pmm_no_leak=1"):
            return f"a program leaked frames: {row}"
    stack = [match for line in lines if (match := STACK.match(line))]
    if len(stack) != 1 or int(stack[0][2]) - int(stack[0][1]) < SPARE_KIB:
        return f"the kernel's stack: {[line[0] for line in stack]}"
    return None


def check_left_out(output: str, reasons: dict[str, str]) -> str | None:
    """Each device in `reasons` was attached, refused by its driver for that
    reason and detached, and the desktop ran without any."""
    lines = [line.rstrip("\r") for line in output.splitlines()]
    problem = check_common(output, lines)
    if problem:
        return problem
    attached = [match[1] for line in lines if (match := ATTACHED.match(line))]
    left = [line for line in lines if line.startswith("WOLFOS_DEVICE_LEFT_OUT ")]
    if attached != list(reasons) or left != [
            f"WOLFOS_DEVICE_LEFT_OUT name={name} reason={why}" for name, why in reasons.items()]:
        return f"attached {attached}, left out {left}"
    closed = [match for line in lines if (match := CLOSED.match(line))]
    mapped = sum(DEVICES[name][0] for name in reasons)
    if len(closed) != 1 or (int(closed[0][1]), int(closed[0][2])) != (0, 2 * mapped):
        return "the unit was not shut down with every mapping revoked"
    ready = [place for place, line in enumerate(lines) if line.startswith("WOLFOS_DESKTOP_READY ")]
    if len(ready) != 1 or lines.count("WOLFOS_DESKTOP_HALT") != 1 or ready[0] < lines.index(left[-1]):
        return "the desktop did not run without them"
    return None


def check_output(output: str, devices: tuple[str, ...], amd: bool = False) -> str | None:
    """The kernel's account of one boot behind the unit: `devices`, outermost
    first, attached apart, probed and detached; or what is wrong with it."""
    if "WOLFOS_DEVICE_LEFT_OUT" in output:
        return "a device was left out"
    lines = [line.rstrip("\r") for line in output.splitlines()]
    problem = check_common(output, lines)
    if problem:
        return problem
    found = {}
    begin, end = (AMD_UNIT, AMD_CLOSED) if amd else (UNIT, CLOSED)
    for name, pattern in (("begin", begin), ("attached", ATTACHED), ("served", SERVED), ("closed", end)):
        found[name] = [(at, match) for at, line in enumerate(lines) if (match := pattern.match(line))]
    if len(found["begin"]) != 1 or len(found["closed"]) != 1:
        return "the unit was not set up and shut down once"
    if [match[1] for _, match in found["attached"]] != list(devices):
        return f"attached {[match[1] for _, match in found['attached']]}, want {list(devices)}"
    # The last one attached is the first one done.
    if [match[1] for _, match in found["served"]] != list(reversed(devices)):
        return f"served {[match[1] for _, match in found['served']]}, want {list(reversed(devices))}"
    mapped = 0
    for index, (_, match) in enumerate(found["attached"]):
        name, bus, slot, function, source, domain, base, *frames = match.groups()
        if int(source, 16) != int(bus, 16) << 8 | int(slot, 16) << 3 | int(function):
            return f"{name}: wrong requester {source}"
        if int(domain) != index + 1 or int(base, 16) != IOVA_BASE + index * IOVA_STEP:
            return f"{name}: domain {domain} at {base} is not its own"
        if tuple(map(int, frames)) != DEVICES[name]:
            return f"{name}: frames {frames}, want {DEVICES[name]}"
        served = found["served"][len(devices) - 1 - index][1]
        # The outermost has no device outside it to aim at. VT-d records each
        # of the three or two writes it refuses, QEMU's AMD-Vi none.
        records = 0 if amd else 2 + bool(index)
        if served.groups()[1:] != (domain, "1" if index else "0", frames[0], str(records)):
            return f"{name}: {served[0]}"
        mapped += int(frames[0])
    at = [place for name in ("begin", "attached", "served", "closed") for place, _ in found[name]]
    ready = [place for place, line in enumerate(lines) if line.startswith("WOLFOS_DESKTOP_READY ")]
    halted = [place for place, line in enumerate(lines) if line == "WOLFOS_DESKTOP_HALT"]
    if at != sorted(at) or len(ready) != 1 or len(halted) != 1:
        return "evidence out of order"
    if devices and not found["attached"][-1][0] < ready[0] < halted[0] < found["served"][0][0]:
        return "the desktop did not run inside every device's domain"
    closed = found["closed"][0][1]
    # Each frame is published once and revoked once.
    if (int(closed[1]), int(closed[2])) != (len(devices), 2 * mapped):
        return f"unit summary {closed.groups()} for {len(devices)} devices of {mapped} frames"
    return None


def check_unprotected(output: str) -> str | None:
    """Without a unit no device may be touched and the desktop still runs."""
    for marker in ("WOLFOS_DEVICE_", "WOLFOS_DISK_FOUND", "WOLFOS_NET_ONLINE", "WOLFOS_DEVICES_BEGIN",
                   "WOLFOS_DESKTOP_ERROR", "WOLFOS_DESKTOP_UNAVAILABLE") + COMMON_FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for needed in ("WOLFOS_DEVICES_NOT_USED reason=no_single_remapping_unit", "WOLFOS_DEVICES_NONE",
                   "WOLFOS_DESKTOP_HALT"):
        if output.count(needed) != 1:
            return f"want one {needed}"
    return None


class Desktop(NetDesktop):
    """The booted desktop with any devices, typed at like a person would.
    Without an ISO it starts from its disk."""

    # What it says once it can be typed at.
    READY = ("WOLFOS_DESKTOP_READY ", "focus=terminal\r\n")

    def __init__(self, iso: Path | None, root: Path, devices: list[str], environment: dict[str, str] | None = None):
        control = root / "qmp.sock"
        control.unlink(missing_ok=True)
        self.output = bytearray()
        self.deadline = time.monotonic() + 150
        self.proc = subprocess.Popen(
            ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std", "-nic", "none",
             "-cpu", "qemu64,+rdrand,+rdseed,enforce", *(["-cdrom", str(iso.resolve()), "-boot", "d"] if iso else []),
             "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot", "-action", "panic=shutdown",
             *devices, "-qmp", f"unix:{control},server=on,wait=off"],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0,
            env={**os.environ, **(environment or {})})
        try:
            self.qmp = Qmp(control, self.deadline)
            for line in self.READY:
                self.wait(line)
        except Exception:
            print(self.text()[-8000:], file=sys.stderr)
            self.stop()
            raise

    def text(self) -> str:
        return self.output.decode(errors="replace")

    def halt(self, last: str = "WOLFOS_DEVICES_RETURNED ") -> str:
        self.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
        self.wait(last)
        self.wait("\r\n", self.output.index(last.encode()))
        return self.text()

    def fetch(self, port: int):
        pid = self.start(f"fetch 10.0.2.2:{port}/a/page")
        self.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={len(PAGE)}\r\n")
        self.ended("fetch", pid)


USB = ["-device", "qemu-xhci,id=usb", "-device", "usb-kbd,bus=usb.0"]
AMD_UNIT_DEVICE = ["-device", "amd-iommu,intremap=on"]
UNIT_DEVICE = ["-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on"]
NETWORK = ["-netdev", "user,id=n0,ipv6=off", "-device", f"e1000e,netdev=n0,mac={mac_text(GUEST_MAC)},id=nic0"]


def sound(root: Path) -> tuple[list[str], dict[str, str], Path]:
    """QEMU's HDA controller between a file it records from and one it plays
    into: files and null plugins only, no host sound device."""
    raw, sink, config = root / "input.raw", root / "output.raw", root / "alsa.conf"
    raw.write_bytes(b"".join(struct.pack("<hh", *sample(i)) for i in range(64)) * 200000)
    config.write_text(f'pcm.wolf_fixture {{ type file slave.pcm {{ type null }} '
                      f'file "/dev/null" infile "{raw}" format "raw" }}\n'
                      f'pcm.wolf_sink {{ type file slave.pcm {{ type null }} file "{sink}" format "raw" }}\n')
    audio = ("alsa,id=audio,in.dev=wolf_fixture,out.dev=wolf_sink,in.frequency=48000,"
             "in.channels=2,in.format=s16,in.try-poll=off,in.period-length=10000,in.buffer-length=40000,"
             "out.frequency=48000,out.channels=2,out.format=s16,out.try-poll=off,"
             "out.period-length=10000,out.buffer-length=40000")
    return (["-audiodev", audio, "-device", "ich9-intel-hda", "-device", "hda-duplex,audiodev=audio,mixer=off,cad=0"],
            {"ALSA_CONFIG_PATH": str(config)}, sink)


def nvme(image: Path, slow: str = "") -> list[str]:
    return ["-drive", f"file={image},format=raw,if=none,id=disk{slow}", "-device", "nvme,serial=WOLFDESK,drive=disk"]


def sata(image: Path, slow: str = "") -> list[str]:
    return ["-drive", f"file={image},format=raw,if=none,id=disk{slow}", "-device", "ide-hd,drive=disk,bus=ide.0"]


def require(problem: str | None):
    if problem:
        raise ValueError(problem)


def check_tone(sink: Path, played: tuple[int, int] = TONE):
    """The whole tone and nothing else, sample for sample."""
    heard = sounds(sink.read_bytes()[:sink.stat().st_size // 4 * 4])
    expected, _ = trimmed(tone(*played))
    if len(heard) != 1 or mono(heard[0]) != expected:
        raise ValueError(f"heard {[len(one) for one in heard]} frames, want the {len(expected)} of one tone")


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-protected-") as tmp, Host(page) as web:
        root = Path(tmp)
        image = root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))

        def boot(name, body, devices, environment=None) -> str:
            desktop = Desktop(iso, root, devices, environment)
            try:
                body(desktop)
                print(f"--- {name} ---\n{desktop.text()}", flush=True)
                return desktop.text()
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
            # All three devices at work together.
            playing = desktop.start(f"play tone {TONE[0]} {TONE[1]}", allow=False)
            recording = desktop.start("record 500", allow=False)
            desktop.enter(f"mic allow {recording}", f"WOLFOS_AUDIO_MIC pid={recording} allowed=1\r\n")
            desktop.fetch(web.port)
            desktop.wait(f"WOLFOS_APP_SAVED pid={recording} path=data/record/last.wav bytes={WAV_BYTES}")
            desktop.ended("record", recording)
            if f"WOLFOS_APP_EXIT name=play pid={playing} ".encode() in desktop.output:
                raise ValueError("the tone was over before the network and the disk were done")
            desktop.ended("play", playing)
            desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            time.sleep(0.4)
            desktop.halt()

        audio, environment, sink = sound(root)
        whole = [*USB, *nvme(image), *NETWORK, *audio]
        output = boot("USB, disk, network and sound", everything, [*UNIT_DEVICE, *whole], environment)
        require(check_output(output, ("xhci", "nvme", "e1000e", "hda")))
        if "WOLFOS_AUDIO_DESKTOP_OK play_restarts=0 record_restarts=0" not in output:
            raise ValueError("the sound was interrupted")
        check_tone(sink)
        written = image.read_bytes()
        fixture = struct.pack("<hh", *sample(20)) + struct.pack("<hh", *sample(21))
        if PAGE[:512] not in written or fixture not in written:
            raise ValueError("the page or the recording is not on the image")
        print("PASS: a page fetched and a sound recorded onto the disk while a tone played, each device in its own "
              "domain; every stray write denied", flush=True)

        def again(desktop):
            desktop.wait(ONLINE)
            desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            desktop.enter("run play data/record/last.wav", "WOLFOS_APP_EXIT name=play ")
            desktop.fetch(web.port)
            desktop.halt()

        output = boot("the same disk on SATA, no sound", again, [*UNIT_DEVICE, *sata(image), *NETWORK])
        require(check_output(output, ("ahci", "e1000e")))
        if "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk " not in output or "layout=us " not in output:
            raise ValueError("the volume of the first boot was not mounted")
        if [request for request, _ in web.received] != [b"GET /a/page HTTP/1.0\r\nHost: 10.0.2.2\r\n\r\n"] * 2:
            raise ValueError(f"the page was asked for as {web.received}")
        print("PASS: the same files on a SATA disk beside the network; no sound device was missed", flush=True)

        before = image.read_bytes()
        output = boot("no remapping unit", lambda desktop: desktop.halt("WOLFOS_DEVICES_NONE"),
                      # A keyboard there would be typed at, and nothing may read it.
                      [*USB[:2], *whole[len(USB):]], environment)
        require(check_unprotected(output))
        if image.read_bytes() != before:
            raise ValueError("a disk nothing protects was written")
        print("PASS: without a remapping unit no device was used and the desktop ran", flush=True)

        # QEMU's codec with volume controls has another vendor number.
        unknown = ["-audiodev", "none,id=silent", "-device", "ich9-intel-hda", "-device", "hda-duplex,audiodev=silent"]
        output = boot("devices no driver can use", lambda desktop: desktop.halt(), [*UNIT_DEVICE, *unknown])
        require(check_left_out(output, {"ahci": "no_sata_disk", "hda": "not_synthetic_capture_codec"}))
        print("PASS: devices their drivers refused were detached and the desktop ran without them", flush=True)

        output = boot("all of them behind AMD-Vi", again, [*AMD_UNIT_DEVICE, *whole], environment)
        require(check_output(output, ("xhci", "nvme", "e1000e", "hda"), amd=True))
        if "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk " not in output or "layout=us " not in output:
            raise ValueError("the volume of the first boot was not mounted")
        if len(web.received) != 3:
            raise ValueError(f"the page was asked for as {web.received}")
        print("PASS: the same machine behind AMD-Vi: disk, network and sound in domains of their own, "
              "and no stray write got through", flush=True)

        unfinished = []

        def patient(desktop):
            playing = desktop.start(f"play tone {TONE[0]} {TONE[1]}", allow=False)
            recording = desktop.start("record 500", allow=False)
            desktop.enter(f"mic allow {recording}", f"WOLFOS_AUDIO_MIC pid={recording} allowed=1\r\n")
            desktop.wait(f"WOLFOS_APP_SAVED pid={recording} path=data/record/last.wav bytes={WAV_BYTES}")
            if f"WOLFOS_APP_EXIT name=play pid={playing} ".encode() in desktop.output:
                raise ValueError("the tone was over before the disk was done")
            desktop.ended("record", recording)
            desktop.fetch(web.port)
            if f"WOLFOS_APP_EXIT name=play pid={playing} ".encode() in desktop.output:
                raise ValueError("the tone was over before the network was done")
            unfinished.append(image.read_bytes())
            desktop.ended("play", playing)
            desktop.halt()

        for name, disk in (("nvme", nvme), ("ahci", sata)):
            sink.unlink()
            output = boot(f"a slow {name} disk", patient, [*UNIT_DEVICE, *disk(image, SLOW), *NETWORK, *audio], environment)
            require(check_output(output, (name, "e1000e", "hda")))
            if not re.search(r"(?m)^WOLFOS_DISK_QUEUE writes=\d+ flushes=\d+ promised=[1-9]", output):
                raise ValueError("no save was left to the disk")
            if unfinished.pop() == image.read_bytes():
                raise ValueError("the disk was done before the network: nothing shows that one did not wait for the other")
            if "WOLFOS_AUDIO_DESKTOP_OK play_restarts=0 record_restarts=0" not in output:
                raise ValueError("the sound was interrupted")
            check_tone(sink)
            print(f"PASS: a tone went on whole and a page came while a slow {name} disk wrote", flush=True)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: protected_desktop_smoke.py PROTECTED_DESKTOP_ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
