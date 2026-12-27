#!/usr/bin/env python3
"""USB Audio Class 1 and 2 devices behind the WolfAudio mixer (ADR-0426).

The same kernel meets two devices. QEMU's usb-audio is a full-speed UAC1
speaker whose sound QEMU writes to a WAV file. `usbredir_audio_device.py` is
a high-speed UAC2 headset with an asynchronous sink, a feedback endpoint and
a microphone. On each, two programs play together through the mixer, one of
them at half volume; on the headset a program also records, only once it has
consent, and plays back what it heard. The device is then unplugged in the
middle of a sound and plugged in again, and plays once more.

The host compares every sample that reached the device with what the
programs computed and with what the microphone said.
"""
from pathlib import Path
import re
import select
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

from usbredir_audio_device import FRAMES_PER_MS, Headset, PRODUCT, VENDOR, mic
from xhci_hotplug_smoke import Qmp
from xhci_smoke import FORBIDDEN

FIRST, SECOND, ECHO, AGAIN = 36_000, 12_000, 12_000, 9_600
# The kernel asks for the unplugging with 400 ms written, of which the mixer,
# the driver and QEMU's device may still hold most.
MIDDLE = 4_800
DEVICE_BUFFER = 24_576  # bytes, 128 ms
DETACH = re.compile(r"WOLFOS_USB_AUDIO stage=detach port=\d+")
ATTACH = re.compile(r"WOLFOS_USB_AUDIO stage=attach port=\d+")
DEVICE = {
    1: "speed=full class=1 vendor=0x46f4 product=0x0002 refused=0",
    2: f"speed=high class=2 vendor={VENDOR:#06x} product={PRODUCT:#06x} refused=1",
}
FORMATS = {
    1: ["direction=play interface=1 alternate=1 endpoint=0x01 channels=2 bits=16 subslot=2 packets_per_ms=1 "
        "sync=Synchronous feedback=0 clock=fixed"],
    2: ["direction=play interface=1 alternate=1 endpoint=0x01 channels=2 bits=24 subslot=4 packets_per_ms=8 "
        "sync=Asynchronous feedback=1 clock=source",
        "direction=record interface=2 alternate=1 endpoint=0x82 channels=1 bits=24 subslot=3 packets_per_ms=8 "
        "sync=Asynchronous feedback=0 clock=source"],
}
OK = re.compile(
    rf"WOLFOS_USB_AUDIO_OK programs=2 first={FIRST} second={SECOND} recorded=(\d+) unplugged=1 replugged=1 again={AGAIN} "
    r"feedback=(\d+) restarts=(\d+)/(\d+) dropped=0 failed=0 purged=1"
)


def tone(p, i):
    """`tone` in kernel/src/usb_audio_smoke.rs."""
    ramp = lambda step, period, scale=1: (i * step % period - period // 2) * scale
    return [(ramp(7, 12289), ramp(1, 8191)), (ramp(3, 4099), ramp(5, 6007)), (ramp(1, 977, 8), ramp(11, 1999))][p]


def half(value):
    return int(value * 50 / 100)  # towards zero, as the kernel rounds


class Listener:
    """Reads one device's frames in order: silence, then a whole sound."""

    def __init__(self, frames):
        self.frames, self.at = frames, 0

    def silence(self):
        while self.at < len(self.frames) and self.frames[self.at] == (0, 0):
            self.at += 1

    def sound(self, name, expected):
        self.silence()
        heard = self.frames[self.at:self.at + len(expected)]
        if heard != expected:
            wrong = next((i for i, (a, b) in enumerate(zip(heard, expected)) if a != b), len(heard))
            raise ValueError(f"{name} differs at its frame {wrong} of {len(expected)}")
        self.at += len(expected)

    def pair(self):
        """The first sound with the second over it from some frame on."""
        self.silence()
        rest = [(a - x, b - y) for (a, b), (x, y) in zip(self.frames[self.at:self.at + FIRST], (tone(0, i) for i in range(FIRST)))]
        start = next((i for i, frame in enumerate(rest) if any(frame)), None)
        if start is None or not 0 < start <= FIRST - SECOND:
            raise ValueError(f"the second sound starts at {start}")
        second = [tuple(map(half, tone(1, i))) for i in range(SECOND)]
        if rest != [(0, 0)] * start + second + [(0, 0)] * (FIRST - start - SECOND):
            second += [(0, 0)] * (FIRST - start - SECOND)
            wrong = next(i for i, (a, b) in enumerate(zip(rest[start:], second)) if a != b)
            raise ValueError(f"the two sounds are not their exact sum: wrong {wrong} frames after the second began")
        self.at += FIRST
        return start

    def echo(self):
        """What the program recorded: the microphone, unbroken."""
        self.silence()
        first = self.frames[self.at][0]
        back = pow(37, -1, 65535)
        start = ((first % 65536) - 1) * back % 65535
        self.sound("the recording", [(mic(start + i),) * 2 for i in range(ECHO)])
        return start

    def cut_short(self):
        """The sound that was playing when the device left."""
        self.silence()
        count = 0
        while self.at < len(self.frames) and self.frames[self.at] == tone(0, count):
            self.at += 1
            count += 1
        if count < MIDDLE:
            raise ValueError(f"only {count} frames before the unplug, then {self.frames[self.at:self.at + 4]}, {len(self.frames) - self.at} left")
        return count

    def end(self):
        self.silence()
        if self.at != len(self.frames):
            raise ValueError(f"{len(self.frames) - self.at} unexplained frames at the end")


def frames16(raw):
    return list(struct.iter_unpack("<hh", raw[:len(raw) // 4 * 4]))


def frames32(raw):
    out = []
    for left, right in struct.iter_unpack("<ii", raw):
        if (left | right) & 0xFFFF:
            raise ValueError("a 24-bit sample has more than the 16 bits it was made of")
        out.append((left >> 16, right >> 16))
    return out


def check_output(output, version):
    rows = [row.rstrip("\r") for row in output.splitlines()]
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name in ("DEVICE_FAILED", "WOLFOS_XHCI_ERROR"):
        if name in output:
            return f"the kernel reported {name}"
    devices = [row for row in rows if row.startswith("WOLFOS_USB_AUDIO_DEVICE ")]
    if len(devices) != 2 or any(not row.endswith(DEVICE[version]) for row in devices):
        return f"want the device described twice alike, found {devices}"
    formats = [row.removeprefix("WOLFOS_USB_AUDIO_FORMAT ") for row in rows if row.startswith("WOLFOS_USB_AUDIO_FORMAT ")]
    if formats != FORMATS[version] * 2:
        return f"formats {formats}"
    ok = [(i, OK.fullmatch(row)) for i, row in enumerate(rows) if row.startswith("WOLFOS_USB_AUDIO_OK ")]
    if len(ok) != 1 or ok[0][1] is None:
        return "the summary is missing or wrong"
    at, ok = ok[0]
    recorded, feedbacks = int(ok[1]), int(ok[2])
    if (recorded, feedbacks > 100) != ((ECHO, True) if version == 2 else (0, False)):
        return f"recorded={recorded} feedback={feedbacks} on a class {version} device"
    stages = [[i for i, row in enumerate(rows) if stage.fullmatch(row)] for stage in (DETACH, ATTACH)]
    ends = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_XHCI_OK ")] + [i for i, row in enumerate(rows) if row == "WOLFOS_BOOT_OK"]
    if [len(s) for s in stages] != [1, 1] or len(ends) != 2:
        return "a stage or the end of the proof is missing"
    order = [stages[0][0], stages[1][0], at, *ends]
    return None if order == sorted(order) else "lines out of order"


def check_pace(packets):
    """Well into the first sound, the packets follow the feedback."""
    if not set(packets) <= {6, 7}:
        raise ValueError(f"packets of {sorted(set(packets))} frames")
    window = packets[3200:3200 + 1600]
    if len(window) < 1600 or abs(sum(window) - FRAMES_PER_MS * 200) > 1:
        raise ValueError(f"{sum(window)} frames in 200 ms, the device asked for {FRAMES_PER_MS * 200}")


def drive(cmd, control: Path, stages, device=None, seconds=150) -> str:
    """Run QEMU, whose monitor is at `control`, to a clean exit and return
    its serial output. A line that a pattern of `stages` matches calls that
    pattern's function. `device` is a software device it is connected to."""
    qemu = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
    deadline = time.monotonic() + seconds
    output, line = bytearray(), bytearray()
    try:
        while not control.exists() and time.monotonic() < deadline and qemu.poll() is None:
            time.sleep(0.05)
        qmp = Qmp(control)
        while True:
            if not select.select([qemu.stdout], [], [], max(0.0, deadline - time.monotonic()))[0]:
                raise TimeoutError(f"no exit within {seconds} s")
            byte = qemu.stdout.read(1)
            if not byte:
                break
            output += byte
            if byte != b"\n":
                line += byte
                continue
            text = line.decode(errors="replace").rstrip("\r")
            line.clear()
            if text.startswith(("WOLFOS_XHCI_TEST_FAILED", "WOLFOS_QEMU_IOMMU_FAIL")):
                raise ValueError(f"the kernel's proof failed; device: {device and device.failure!r}\n" + output.decode(errors="replace"))
            for pattern, act in stages.items():
                if pattern.fullmatch(text):
                    act(qmp)
        code = qemu.wait(timeout=30)
    except (OSError, TimeoutError, subprocess.TimeoutExpired) as error:
        raise ValueError(f"QEMU run: {error}; device: {device and device.failure}\n{output.decode(errors='replace')}") from error
    finally:
        if qemu.poll() is None:
            qemu.kill()
            qemu.wait()
    text = output.decode(errors="replace")
    print(text, flush=True)
    if device:
        device.join(timeout=10)
        if device.failure:
            raise ValueError(f"the device refused the guest: {device.failure!r}")
    if code != 33:
        raise ValueError(f"QEMU exit {code}, expected 33: {qemu.stderr.read().decode(errors='replace')}")
    return text


def run(iso: Path, version: int, machine=("-smp", "2"), check=None) -> str:
    """One device's whole run on `machine`; `check` finds what else is wrong
    with the serial output."""
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-audio-") as tmp:
        root = Path(tmp)
        control, wav = root / "qmp.sock", root / "sound.wav"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", *machine, "-vga", "std", "-nic", "none",
               "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", "stdio", "-monitor", "none", "-display", "none",
               "-no-reboot", "-qmp", f"unix:{control},server=on,wait=off",
               "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04", "-device", "qemu-xhci,id=xhci"]
        headset = None
        if version == 1:
            plug = {"driver": "usb-audio", "bus": "xhci.0", "port": "1", "audiodev": "snd", "id": "snd0",
                    # QEMU's device drops what its own buffer cannot hold
                    # while its audio timer is late.
                    "buffer": str(DEVICE_BUFFER)}
            cmd += ["-audiodev", f"wav,id=snd,path={wav},out.frequency=48000,out.channels=2,out.format=s16",
                    "-device", ",".join([plug["driver"]] + [f"{k}={v}" for k, v in plug.items() if k != "driver"])]
        else:
            listener = socket.socket(socket.AF_UNIX)
            listener.bind(str(root / "usb.sock"))
            listener.listen(1)
            headset = Headset(listener)
            headset.start()
            cmd += ["-chardev", f"socket,id=usb,path={root / 'usb.sock'}",
                    "-device", "usb-redir,chardev=usb,bus=xhci.0,port=1,id=headset"]
        def detach(qmp):
            nonlocal first_wav
            if headset:
                return headset.unplug()
            qmp.run("device_del", id="snd0")
            qmp.await_event("DEVICE_DELETED")
            # QEMU writes the file anew for the next device.
            first_wav = wav.read_bytes()

        first_wav = None
        attach = (lambda qmp: headset.plug()) if headset else (lambda qmp: qmp.run("device_add", **plug))
        text = drive(cmd, control, {DETACH: detach, ATTACH: attach}, headset)
        problem = check_output(text, version) or (check and check(text))
        if problem:
            raise ValueError(problem)
        if headset:
            if len(headset.played) != 2:
                raise ValueError(f"plugged in {len(headset.played)} times")
            before, after = (Listener(frames32(raw)) for raw in headset.played)
            check_pace(headset.packets[0])
        else:
            before, after = (Listener(frames16(raw[44:])) for raw in (first_wav, wav.read_bytes()))
        joined = before.pair()
        said = f", {ECHO} recorded frames came back unbroken from frame {before.echo()}" if headset else ""
        cut = before.cut_short()
        before.end()
        after.sound("the sound after the plug", [tone(2, i) for i in range(AGAIN)])
        after.end()
        return f"the second sound joined at frame {joined}{said}; {cut} frames before the unplug, {AGAIN} after the plug"


def side_by_side(jobs) -> int:
    """Run (name, function) pairs at once, as they share nothing, and tell
    how each went."""
    results = {}

    def one(name, job):
        try:
            results[name] = (True, job())
        except ValueError as error:
            results[name] = (False, str(error))

    threads = [threading.Thread(target=one, args=job) for job in jobs]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    for name, _ in jobs:
        good, text = results.get(name, (False, "the run died"))
        print(f"{'PASS' if good else 'FAIL'}: {name}: {text}")
    return 0 if len(results) == len(jobs) and all(good for good, _ in results.values()) else 1


def main() -> int:
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file():
        print("Usage: usb_audio_smoke.py ISO [1|2]")
        return 2
    versions = [int(sys.argv[2])] if len(sys.argv) == 3 else [1, 2]
    return side_by_side([(f"USB Audio Class {v}", lambda v=v: run(Path(sys.argv[1]), v)) for v in versions])


if __name__ == "__main__":
    sys.exit(main())
