#!/usr/bin/env python3
"""USB sound on a normal boot (ADR-0471): the ISO everybody starts, on a
machine with a built-in sound device (HDA) and an xHCI controller behind VT-d.

One tone plays from beginning to end while a USB speaker (QEMU's usb-audio,
full speed, UAC1) and then a headset (`usbredir_audio_device.py`, high speed,
UAC2, 24 bits) are plugged in and pulled out. The host puts together what each
device was given: pieces of the one tone, in order, sample for sample, with
nothing missing where one was plugged in and a short gap where one was pulled
out. Then a program records the headset's
microphone, once it may, and plays that back on it; and a recording that began
on the headset ends on the built-in microphone when the headset is pulled out.

This proves nothing about physical devices."""
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, require, sound
from qemu_desktop_usb_smoke import CONTROLLER, check
from qemu_wolfaudio_play_smoke import RECORDED, check_recorded, mono, tone, trimmed
from usb_audio_smoke import frames16, frames32
from usbredir_audio_device import Headset, mic

# At 439 Hz no second of the tone is like another part of itself: a piece's
# place in it is known by its samples, but for whole seconds.
HZ, MS = 439, 9000
PERIOD = 48000
# QEMU's HDA codec throws its whole buffer away when QEMU is held up, as it is
# while the speaker is added. Then this much is missing in the file, at once.
CODEC = 2048
# What a device pulled out may still have held: the driver's 85 ms and QEMU's
# device up to 128 ms; and the time to notice.
GAP = 48 * 300
# `record` keeps the last RECORDED frames.
RECORD_MS = 1500


def pieces(expected: list[int], heard: dict[str, list[int]], order: list[str]) -> list[tuple[str, int, int]]:
    """Each piece's device, place and length in the one tone, as it went from
    device to device in `order`; everything heard belongs to one. A device's
    pieces may follow one another at once: QEMU writes nothing down while a
    device does not play. `CODEC` may be missing once, in the first."""
    found, at, left = [], 0, dict(heard)

    def same(rest, start):
        return next((i for i, (a, b) in enumerate(zip(rest, expected[start:])) if a != b), min(len(rest), len(expected) - start))

    for name in order:
        rest = left[name]
        begin = next((i for i, value in enumerate(rest) if value), len(rest))
        # The tone is 0 now and then, at the start of a piece too.
        rest = rest[begin:]
        start = next((i for i in range(at, min(at + PERIOD, len(expected))) if expected[i:i + 64] == rest[:64]), None)
        if start is None or not rest:
            raise ValueError(f"{name}: {len(rest)} samples begin nowhere in the tone after its sample {at}")
        length = same(rest, start)
        left[name], at = rest[length:], start + length
        if not found and (more := same(left[name], at + CODEC)) >= 64:
            left[name], at = left[name][more:], at + CODEC + more
        found.append((name, start, at - start))
    if any(any(rest) for rest in left.values()):
        raise ValueError(f"heard besides the tone: { {name: len(rest) for name, rest in left.items()} }")
    return found


def check_whole(expected: list[int], found: list[tuple[str, int, int]], devices: list[str]) -> list[int]:
    """The gaps of a tone that went from device to device and ended."""
    if [name for name, _, _ in found] != devices:
        raise ValueError(f"heard on {[name for name, _, _ in found]}, want {devices}")
    ends = [0] + [start + length for _, start, length in found]
    gaps = [start - end for (_, start, _), end in zip(found, ends)]
    # The first beginning, and every device that was plugged in.
    if gaps[0] != 0 or any(gaps[1::2]) or ends[-1] != len(expected) or max(gaps) > GAP or min(length for _, _, length in found) < 48 * 200:
        raise ValueError(f"gaps {gaps}, end {ends[-1]} of {len(expected)}, pieces {found}")
    return gaps[1:]


def trimmed_frames(frames: list[tuple[int, int]]) -> list[tuple[int, int]]:
    loud = [i for i, frame in enumerate(frames) if any(frame)]
    if not loud:
        raise ValueError("nothing was heard")
    return frames[loud[0]:loud[-1] + 1]


def said(frames: list[tuple[int, int]]) -> int:
    """The microphone's number of the first of these frames, unbroken."""
    first = (frames[0][0] % 65536 - 1) * pow(37, -1, 65535) % 65535
    if frames != [(mic(first + i),) * 2 for i in range(len(frames))]:
        raise ValueError(f"{len(frames)} frames are not the headset's microphone, unbroken")
    return first


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-sound-") as tmp, socket.socket(socket.AF_UNIX) as listener:
        root = Path(tmp)
        wav, channel = root / "speaker.wav", root / "usb.sock"
        listener.bind(str(channel))
        listener.listen(1)
        headset = Headset(listener, own_clock=True)
        headset.start()
        built_in, environment, sink = sound(root)
        devices = [*built_in, "-audiodev", f"wav,id=wav,path={wav},out.frequency=48000,out.channels=2,out.format=s16",
                   "-chardev", f"socket,id=channel,path={channel}",
                   "-device", "usb-redir,chardev=channel,bus=usb.0,port=1,id=headset"]
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, *devices], environment)

        def after(act, *lines):
            start = len(desktop.output)
            act()
            for line in lines:
                desktop.wait(line, start)

        def heard() -> bytes:
            return sink.read_bytes()[:sink.stat().st_size // 4 * 4]

        def quiet():
            """The program's last sound has left the device."""
            time.sleep(0.5)

        gone = "WOLFOS_USB_UNPLUGGED "
        try:
            # Its plug is in from the start here; out of it, nothing is.
            desktop.wait("kind=sound\r\n")
            after(headset.unplug, gone)
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            playing = desktop.start(f"play tone {HZ} {MS}", allow=False)
            time.sleep(0.8)
            after(lambda: desktop.qmp.execute("device_add", driver="usb-audio", bus="usb.0", port="2", audiodev="wav",
                                              buffer=24576, id="speaker"),
                  "kind=sound\r\n", "WOLFOS_USB_SOUND direction=play open=1\r\n")
            time.sleep(1)
            after(lambda: desktop.qmp.execute("device_del", id="speaker"), gone)
            time.sleep(1)
            after(headset.plug, "kind=sound\r\n", "WOLFOS_USB_SOUND direction=play open=1\r\n")
            time.sleep(1)
            after(headset.unplug, gone)
            desktop.ended("play", playing)
            quiet()
            before = len(heard())

            # The headset hears and says, and the built-in device is silent.
            after(headset.plug, "kind=sound\r\n")

            def record(during=lambda: None):
                pid = desktop.start(f"record {RECORD_MS}", allow=False)
                desktop.enter(f"mic allow {pid}", f"WOLFOS_AUDIO_MIC pid={pid} allowed=1\r\n")
                during()
                desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/record/last.wav bytes={44 + 4 * RECORDED}")
                desktop.ended("record", pid)

            record()
            desktop.ended("play", desktop.start("play data/record/last.wav", allow=False))
            quiet()
            if any(heard()[before:]):
                raise ValueError("the built-in device played beside the headset")
            streams = [frames32(bytes(raw)) for raw in headset.played]

            def pull_out():
                desktop.wait("WOLFOS_USB_SOUND direction=record open=1", desktop.output.rindex(b"WOLFOS_AUDIO_MIC "))
                time.sleep(0.3)
                after(headset.unplug, gone)

            record(pull_out)
            desktop.ended("play", desktop.start("play data/record/last.wav", allow=False))
            quiet()
            output = desktop.halt()
        except BaseException:
            print(desktop.text()[-6000:], file=sys.stderr)
            print(f"the headset: {headset.failure!r}", file=sys.stderr)
            raise
        finally:
            desktop.stop()
        if headset.failure:
            raise ValueError(f"the headset refused the guest: {headset.failure!r}")
        require(check(output, ("xhci", "hda"), ["sound"] * 4, 4, 0))

        raw, silent = heard(), [frames for frames in streams if not any(map(any, frames))]
        if len(streams) != 3 or silent != streams[:1]:
            raise ValueError(f"the headset was given {[len(frames) for frames in streams]} frames")
        expected, _ = trimmed(tone(HZ, MS))
        order = ["built-in", "speaker", "built-in", "headset", "built-in"]
        found = pieces(expected, {"built-in": mono(frames16(raw[:before])), "speaker": mono(frames16(wav.read_bytes()[44:])),
                                  "headset": mono(streams[1])}, order)
        gaps = check_whole(expected, found, order)
        print(f"PASS: one tone went on over four changes of device, {[round(gap / 48) for gap in gaps]} ms missing at each", flush=True)
        own, last = trimmed_frames(streams[2]), trimmed_frames(frames16(raw[before:]))
        said(own)
        if not RECORDED - 1 <= len(own) <= RECORDED:
            raise ValueError(f"the headset's recording has {len(own)} frames")
        print(f"PASS: {len(own)} frames of the headset's microphone came back on it unbroken", flush=True)
        check_recorded(last)
        print("PASS: a recording that began on the headset ended on the built-in microphone, unbroken there", flush=True)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_usb_sound_smoke.py ISO")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
