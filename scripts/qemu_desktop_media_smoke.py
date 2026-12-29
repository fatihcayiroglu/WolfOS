#!/usr/bin/env python3
"""QEMU acceptance for playing sound files in `media` (ADR-0530).

A folder with a WAV, an MP3, a FLAC and a damaged file is played from its first
file on: the host's recording holds the WAV sample for sample, the MP3 as
mpg123 decodes it, within two steps of 65536, and the FLAC, whose 44.1 kHz
become 48, in its length and its tone; the damaged one is passed over. Then the
WAV is stopped and goes on where it was, jumps five seconds ahead, and is half
as loud. This proves nothing about physical devices."""
from __future__ import annotations

from array import array
from pathlib import Path
import math
import struct
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme, sound
from qemu_desktop_pictures_smoke import DISK_BYTES
from qemu_wolfaudio_play_smoke import mono, sounds, trimmed
from wolffs_image import ROOT, Volume

# A tone that rises all the time: no part of it is like another.
MS = 12_000
SAMPLES = ROOT / "model/src/testdata"
# The FLAC file: `tune` of scripts/build_sound_vectors.py, 9000 at 44.1 kHz.
FLAC = (9000, 44100)
# A person's stop is heard within the queue and the device's own buffer.
AGAIN = 48 * 40
JUMP = 48 * 5000


def wav(samples: list[int]) -> bytes:
    data = array("h", samples).tobytes()
    head = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + len(data), b"WAVE", b"fmt ", 16, 1, 1, 48000, 96000, 2, 16, b"data", len(data))
    return head + data


def place(piece: list[int], whole: list[int], after: int = 0) -> int:
    """Where `piece` is in `whole`, all of it, from `after` on."""
    for at in range(after, len(whole) - len(piece) + 1):
        if whole[at:at + 64] == piece[:64] and whole[at:at + len(piece)] == piece:
            return at
    raise ValueError(f"{len(piece)} samples are nowhere in the tone after its sample {after}")


def near(heard, want, most: int) -> int:
    """How far `heard` is from `want` at most; silence at the ends is not
    heard, and a value near it may be."""
    for skip in range(200):
        if len(want) - skip >= len(heard) and all(abs(a - b) <= most for frame, other in zip(heard[:200], want[skip:]) for a, b in zip(frame, other)):
            far = max(abs(a - b) for frame, other in zip(heard, want[skip:]) for a, b in zip(frame, other))
            rest = max((abs(value) for frame in [*want[:skip], *want[skip + len(heard):]] for value in frame), default=0)
            if max(far, rest) <= most:
                return far
    raise ValueError("it is not the sound of the file")


def strength(values: list[float], hz: float) -> float:
    """How much of a tone there is."""
    turn = 2 * math.pi * hz / 48000
    return math.hypot(sum(v * math.cos(turn * n) for n, v in enumerate(values)), sum(v * math.sin(turn * n) for n, v in enumerate(values))) * 2 / len(values)


def check_tune(heard) -> None:
    """`tune` at 48 kHz: its length, and its two voices on each side."""
    want = math.ceil(FLAC[0] * 48000 / FLAC[1])
    if not want - 48 <= len(heard) <= want:
        raise ValueError(f"the FLAC file has {len(heard)} samples for {want}")
    # A saw of 16000 has a tone of 16000 / pi.
    voice = 16000 / math.pi
    for side, own, other in ((0, 44100 / 220, 44100 / 331), (1, 44100 / 331, 44100 / 220)):
        values = [frame[side] for frame in heard]
        got = [strength(values, hz) for hz in (44100 / 147, own, other)]
        if abs(got[0] - voice) > 200 or abs(got[1] - voice) > 200 or got[2] > 400:
            raise ValueError(f"side {side} of the FLAC file has {got}")


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-media-") as tmp:
        root = Path(tmp)
        disk = root / "disk.img"
        with disk.open("wb") as image:
            image.truncate(DISK_BYTES)
        volume = Volume(disk, root)
        volume.format()
        volume.mkdir("sounds")
        whole = [round(9000 * math.sin(2 * math.pi * (300 + 40 * n / 48000) * n / 48000)) for n in range(MS * 48)]
        volume.put("sounds/a-tone.wav", wav(whole))
        volume.put("sounds/b-tune.mp3", (SAMPLES / "tune-varied.mp3").read_bytes())
        volume.put("sounds/c-broken.flac", (SAMPLES / "tune-16.flac").read_bytes()[:30])
        volume.put("sounds/d-tune.flac", (SAMPLES / "tune-16.flac").read_bytes())
        whole, _ = trimmed(whole)
        built_in, environment, sink = sound(root)
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk), *built_in], environment)

        def heard() -> bytes:
            return sink.read_bytes()[:sink.stat().st_size // 4 * 4]

        def until_quiet(least: int, before: int = 0) -> list:
            """What is heard after `before`, once `least` sounds of it ended."""
            end = time.monotonic() + 60
            while time.monotonic() < end:
                time.sleep(1.5)
                raw = heard()
                found = sounds(raw[before:])
                if len(found) >= least and not any(raw[-4 * 960:]):
                    size = len(raw)
                    time.sleep(1.5)
                    if not any(heard()[size:]):
                        return sounds(heard()[before:])
            raise ValueError(f"{len(found)} sounds were heard for {least}")

        def press(*keys: str) -> None:
            for key in keys:
                desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": key}])
                time.sleep(0.15)

        def play(path: str) -> int:
            pid = desktop.start(f"media {path}", allow=False)
            # Its window has the keyboard before a key is for it.
            desktop.wait(f"WOLFOS_APP_WINDOW pid={pid} ")
            time.sleep(0.3)
            return pid

        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            pid = play("sounds/a-tone.wav")
            found = until_quiet(3)
            if len(sys.argv) > 2:
                desktop.qmp.execute("screendump", filename=sys.argv[2])
            if len(found) != 3:
                raise ValueError(f"three files are {len(found)} sounds of {[len(part) for part in found]}")
            if mono(found[0]) != whole:
                raise ValueError(f"the WAV file is {len(found[0])} samples for {len(whole)}, or others")
            print("PASS: a WAV file is heard sample for sample", flush=True)
            pcm = list(struct.iter_unpack("<hh", (SAMPLES / "tune-varied.pcm").read_bytes()))
            print(f"PASS: an MP3 file is heard as another program reads it, {near(found[1], pcm, 2)} of 65536 away at most", flush=True)
            check_tune(found[2])
            print("PASS: a damaged file is passed over, and a FLAC file at 44.1 kHz is heard with its length and tones", flush=True)
            press("q")
            desktop.ended("media", pid)

            before = len(heard())
            pid = play("sounds/a-tone.wav")
            time.sleep(1)
            press("p")
            time.sleep(1.5)
            stopped = len(heard())
            time.sleep(1)
            if any(heard()[stopped:]):
                raise ValueError("it is heard while it is stopped")
            press("p")
            time.sleep(0.6)
            press("dot")
            time.sleep(0.5)
            press("q")
            desktop.ended("media", pid)
            time.sleep(0.5)
            parts = [mono(part) for part in sounds(heard()[before:])]
            if len(parts) < 2 or place(parts[0], whole) != 0:
                raise ValueError(f"stopped and gone on, it is {[len(part) for part in parts]}")
            # The jump leaves no silence that is sure to be long.
            rest = [value for part in parts[1:] for value in part]
            start = next(at for at in range(max(0, len(parts[0]) - AGAIN), len(parts[0]) + 48 * 20) if whole[at:at + 64] == rest[:64])
            same = next(n for n, (a, b) in enumerate(zip(rest, whole[start:])) if a != b)
            jumped = rest[same:]
            jumped = jumped[next(n for n, value in enumerate(jumped) if value):]
            to = place(jumped, whole, start + same)
            if not start + same + JUMP - 48 * 200 <= to <= start + same + JUMP:
                raise ValueError(f"from sample {start + same} it went to {to}")
            print(f"PASS: stopped and gone on nothing is missing, {(len(parts[0]) - start) / 48:.0f} ms are heard twice; it jumps ahead", flush=True)

            before = len(heard())
            pid = play("sounds/a-tone.wav")
            # A slow machine hears nothing yet when the window is there: what
            # it is before the keys is part of the proof.
            end = time.monotonic() + 30
            while sum(map(len, sounds(heard()[before:]))) < 4800:
                if time.monotonic() > end:
                    raise ValueError("it is not heard")
                time.sleep(0.05)
            press("minus", "minus", "minus", "minus", "minus")
            time.sleep(1.5)
            press("q")
            desktop.ended("media", pid)
            time.sleep(0.5)
            loud = [abs(value) for part in sounds(heard()[before:]) for value in mono(part)]
            top = max(whole)
            if max(loud[:480]) != top or max(loud[-9600:]) != top // 4:
                raise ValueError(f"of {top} it begins with {max(loud[:480])}, and has {max(loud[-9600:])} at half the loudness")
            print("PASS: at half the loudness a quarter of the height is heard", flush=True)
            desktop.halt()
        except BaseException:
            print(desktop.text()[-5000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()


def main() -> int:
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file():
        print("usage: qemu_desktop_media_smoke.py ISO [SCREENSHOT]")
        return 2
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, StopIteration, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
