#!/usr/bin/env python3
"""A Windows program plays, records and keeps time on the real desktop
(ADR-0521 and ADR-0545).

The desktop runs behind VT-d with QEMU's HDA controller and an NVMe disk.
`sound.exe`, which knows only winmm, plays: a tone at half WolfAudio's rate in
two parts, the first three times; two tones at once, one on each side, one of
them at half its volume; a file; a beep; and one that it cuts off. Then it
records what QEMU gives the microphone, once the user typed `mic allow PID`.
`play.exe` plays a tone too, through the published SDL2.dll.

The host's recording is compared sample for sample with what is computed here,
and so is what the program kept of the microphone. It proves nothing about a
physical sound device. Both once for 64-bit Windows and once for 32-bit.
"""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme, sound
from qemu_wolfaudio_play_smoke import mono, scaled, sounds, trimmed, wave
from wolfaudio_iommu_smoke import sample
from wolffs_image import Volume


def tone(hertz: int, count: int, rate: int = 48000) -> list[int]:
    return [wave(n * hertz * (48000 // rate) % 48000) for n in range(count)]


def towards_zero(value: int, by: int) -> int:
    return abs(value) // by * (1 if value >= 0 else -1)


def twice(samples: list[int]) -> list[int]:
    """At twice the rate: between two samples their middle."""
    out = samples[:1]
    for last, one in zip(samples, samples[1:]):
        out += [last + towards_zero(one - last, 2), one]
    return out


def beep(hertz: int, count: int, loud: int = 9000) -> list[int]:
    """WolfBridge's `sound::tone`."""
    out = []
    for n in range(count):
        at = n * hertz % 48000
        x = at % 24000
        height = 4 * loud * x * (24000 - x) // (24000 * 24000)
        value = height * min(n, count - 1 - n, 96) // 96
        out.append(value if at < 24000 else -value)
    return out


def same(what: str, heard: list[int], wanted: list[int]) -> None:
    wanted, _ = trimmed(wanted)
    if heard != wanted:
        where = next((n for n, (a, b) in enumerate(zip(heard, wanted)) if a != b), None)
        raise ValueError(f"{what}: {len(heard)} samples for {len(wanted)}, other from {where}")


def check(heard: list[list[tuple[int, int]]]) -> None:
    if len(heard) != 6:
        raise ValueError(f"heard {[len(one) for one in heard]} for six sounds")
    looped, both, file, beeped, cut, played = heard
    same("the parts", mono(looped), twice(tone(440, 4800, 24000) * 3 + tone(550, 2400, 24000)))
    for side, wanted in enumerate((tone(300, 24000), [scaled(v, 0x8000 / 0xffff * 100) for v in tone(700, 24000)])):
        one = [frame[side] for frame in both]
        same(f"side {side}", trimmed(one)[0], wanted)
    same("the file", mono(file), tone(500, 9600))
    same("the beep", mono(beeped), beep(1000, 4800))
    # It was stopped some time after 400 ms, before two seconds were over.
    whole, _ = trimmed(tone(400, 96000))
    cut = mono(cut)
    if not 48000 * 0.2 < len(cut) < 48000 * 1.9 or cut != whole[:len(cut)]:
        raise ValueError(f"{len(cut)} samples of the one that was cut off")
    same("what SDL played", mono(played), tone(660, 12000))


def check_recorded(raw: bytes) -> None:
    frames = list(struct.iter_unpack("<hh", raw))
    pattern = [sample(n) for n in range(64)]
    if len(frames) != 4000 or not any(all(frame == pattern[(at + n) % 64] for n, frame in enumerate(frames)) for at in range(64)):
        raise ValueError(f"the recording of {len(frames)} frames is not what the microphone was given")


def proof(iso: Path, programs: Path, win: str) -> None:
    """`win` is the program that runs them."""
    with tempfile.TemporaryDirectory(prefix="wolfos-windows-sound-") as tmp:
        root = Path(tmp)
        image = root / "disk.img"
        with image.open("wb") as disk:
            disk.truncate(32 << 20)
        volume = Volume(image, root)
        volume.format()
        volume.mkdir("data")
        volume.mkdir("data/win")
        for name in ("sound.exe", "play.exe", "SDL2.dll"):
            volume.put(f"data/win/{name}", (programs / name).read_bytes())
        audio, environment, sink = sound(root)
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(image), *audio], environment)
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            pid = desktop.start(f"{win} sound", allow=False)
            desktop.enter(f"mic allow {pid}", f"WOLFOS_AUDIO_MIC pid={pid} allowed=1\r\n")
            desktop.ended(win, pid)
            begun = len(desktop.output)
            pid = desktop.start(f"{win} play", allow=False)
            desktop.wait("path=data/win/play.txt bytes=5\r\n", begun)
            desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": key} for key in ("alt", "f4")])
            desktop.ended(win, pid)
            output = desktop.halt()
        except Exception:
            print(desktop.text()[-8000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                # What the program said is only on the screen.
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(".failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
        for bad in ("WOLFOS_APP_FAULT", "WOLFOS_DEVICE_FAULT", "WOLFOS_AUDIO_DEVICE_FAILED", "WOLFOS_DESKTOP_ERROR"):
            if bad in output:
                raise ValueError(f"{bad} in the log")
        check(sounds(sink.read_bytes()[:sink.stat().st_size // 4 * 4]))
        print(f"PASS: {win}: every sample a Windows program played was heard: a loop, two at once, a file, a beep, one cut off, and one through SDL", flush=True)
        check_recorded(volume.get("data/win/heard.raw"))
        print("PASS: and it recorded what the microphone was given", flush=True)


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} PROTECTED_DESKTOP_ISO PROGRAMS", file=sys.stderr)
        return 2
    try:
        for win, programs in (("win", ""), ("win32", "x86")):
            proof(Path(sys.argv[1]), Path(sys.argv[2]) / programs, win)
    except (OSError, ValueError, RuntimeError, TimeoutError, KeyError, subprocess.SubprocessError) as error:
        print(f"FAIL: {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
