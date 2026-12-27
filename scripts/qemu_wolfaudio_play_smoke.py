#!/usr/bin/env python3
"""Ring 3 programs play and record on the real desktop, behind VT-d.

The desktop runs inside the sealed translation proof with QEMU's HDA
controller behind its mixer (ADR-0425). Programs are typed in WolfTerminal
over QMP. The host records what the device played and compares it, sample
by sample, with what the programs computed; the synthetic input fixture must
come back through `record` and `play`. No host sound device is opened.
"""
from pathlib import Path
import os
import re
import struct
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import Qmp, wait_for
from qemu_wolfaudio_desktop_smoke import command
from wolfaudio_iommu_smoke import FORBIDDEN, sample

SOLO = (440, 600)  # Hz, ms
PAIR = ((300, 3000), (550, 3000))
QUIET = 50  # the second program's volume, set while it plays
RECORDED = (4044 - 44) // 4  # frames in the WAV `record` saves


def wave(at):
    """`wave` in user/apps/play.c."""
    x = at % 24000
    y = 16000 * x * (24000 - x) // (12000 * 12000)
    return y if at < 24000 else -y


def tone(hz, ms):
    return [wave(i * hz % 48000) for i in range(ms * 48)]


def scaled(value, volume):
    """Rounded towards zero, as the kernel does."""
    return int(value * volume / 100)


def sounds(raw):
    """Stereo sounds between silences of 20 ms or more, silence stripped.
    The device leaves 85 ms after a program's last sample."""
    if len(raw) % 4:
        raise ValueError("the host recording has half a frame")
    found, current, quiet = [], [], 0
    for frame in struct.iter_unpack("<hh", raw):
        if any(frame):
            current.append(frame)
            quiet = 0
        elif current:
            current.append(frame)
            quiet += 1
            if quiet == 960:
                found.append(current[:-quiet])
                current, quiet = [], 0
    if current:
        found.append(current[:len(current) - quiet])
    return found


def mono(sound):
    if any(left != right for left, right in sound):
        raise ValueError("left and right differ in a mono tone")
    return [left for left, _ in sound]


def check_recorded(sound):
    """What `record` saved and `play` played: the input fixture, unbroken."""
    pattern = [sample(i) for i in range(64)]
    silent = sum(not any(frame) for frame in pattern)
    if not RECORDED - silent <= len(sound) <= RECORDED:
        raise ValueError(f"the recording has {len(sound)} frames for {RECORDED}")
    if not any(all(frame == pattern[(at + i) % 64] for i, frame in enumerate(sound)) for at in range(64)):
        raise ValueError("the recording is not the input fixture")


def trimmed(values):
    """A tone as `sounds` returns it: no leading or trailing zeros."""
    first = next(i for i, v in enumerate(values) if v)
    last = next(i for i in range(len(values) - 1, -1, -1) if values[i])
    return values[first:last + 1], first


def check_solo(sound):
    expected, _ = trimmed(tone(*SOLO))
    if sound != expected:
        raise ValueError(f"the solo tone differs: {len(sound)} samples for {len(expected)}")


def check_pair(sound):
    """The first program at full volume; the second joins later, changes to
    `QUIET` once, and every sample is the exact sum. Returns (frames in
    which both sound, frame at which the volume changed)."""
    one, skipped = trimmed(tone(*PAIR[0]))
    second = tone(*PAIR[1])
    rest = [v - (one[i] if i < len(one) else 0) for i, v in enumerate(sound)]
    first = next((i for i, v in enumerate(rest) if v), None)
    if first is None:
        raise ValueError("the second program was not heard")
    lead = next(i for i, v in enumerate(second) if v)
    start = first - lead
    if start <= 0 or start >= len(one):
        raise ValueError("the programs did not sound together")
    expected, changed = second, None
    for i, want in enumerate(expected):
        got = rest[start + i] if start + i < len(rest) else 0
        if changed is None and got != want:
            changed = i
        if changed is not None and got != scaled(want, QUIET):
            raise ValueError(f"the second program differs at its frame {i} (volume changed at {changed})")
    if changed is None:
        raise ValueError("the second program's volume never changed")
    if any(rest[start + len(second):]):
        raise ValueError("unexplained samples after the second program")
    return len(one) - start, changed


def run(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-audio-play-") as tmp:
        root = Path(tmp)
        raw, sink, config, socket = root / "input.raw", root / "output.raw", root / "alsa.conf", root / "qmp.sock"
        raw.write_bytes(b"".join(struct.pack("<hh", *sample(i)) for i in range(64)) * 200000)
        # As in wolfaudio_iommu_smoke.py: files and null plugins only.
        config.write_text(f'pcm.wolf_fixture {{ type file slave.pcm {{ type null }} '
                          f'file "/dev/null" infile "{raw}" format "raw" }}\n'
                          f'pcm.wolf_sink {{ type file slave.pcm {{ type null }} file "{sink}" format "raw" }}\n')
        audio = ("alsa,id=audio,in.dev=wolf_fixture,out.dev=wolf_sink,in.frequency=48000,"
                 "in.channels=2,in.format=s16,in.try-poll=off,in.period-length=10000,in.buffer-length=40000,"
                 "out.frequency=48000,out.channels=2,out.format=s16,out.try-poll=off,"
                 "out.period-length=10000,out.buffer-length=40000")
        args = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std", "-nic", "none",
                "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", "stdio", "-monitor", "none",
                "-display", "none", "-no-reboot", "-action", "panic=shutdown",
                "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
                "-audiodev", audio, "-device", "ich9-intel-hda", "-device", "hda-duplex,audiodev=audio,mixer=off,cad=0",
                "-qmp", f"unix:{socket},server=on,wait=off"]
        proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                bufsize=0, env={**os.environ, "ALSA_CONFIG_PATH": str(config)})
        deadline = time.monotonic() + 150
        output = bytearray()
        try:
            qmp = Qmp(socket, deadline)

            def wait(marker, start=0):
                wait_for(proc, output, marker.encode(), deadline, start=start)

            def enter(line, marker):
                start = len(output)
                command(qmp, line)
                wait(marker, start)
                return start

            def start_app(line):
                name = line.split()[1]
                start = enter(line, f"WOLFOS_APP_SPAWN name={name} pid=")
                wait(" frames=", start)
                return int(re.search(rb"WOLFOS_APP_SPAWN name=\w+ pid=(\d+) frames=", output[start:])[1])

            def ended(name, pid, status=0):
                marker = f"WOLFOS_APP_EXIT name={name} pid={pid} exit="
                wait(marker)
                at = output.index(marker.encode())
                wait("\r\n", at)
                row = output[at:].split(b"\r\n")[0].decode()
                if not row.startswith(f"{marker}{status} ") or not row.endswith("pmm_no_leak=1"):
                    raise ValueError(f"unexpected exit: {row}")

            wait("WOLFOS_AUDIO_STREAM_OK ")
            wait("WOLFOS_DESKTOP_READY ")
            wait("focus=terminal\r\n")
            enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            # What the proofs before the desktop played is not of interest.
            before = sink.stat().st_size
            ended("play", start_app(f"run play tone {SOLO[0]} {SOLO[1]}"))
            time.sleep(0.4)
            one = start_app(f"run play tone {PAIR[0][0]} {PAIR[0][1]} &")
            two = start_app(f"run play tone {PAIR[1][0]} {PAIR[1][1]} &")
            enter(f"sound {two} {QUIET}", f"WOLFOS_AUDIO_VOLUME pid={two} volume={QUIET} muted=0\r\n")
            enter("sound", "WOLFOS_DESKTOP_COMMAND name=sound\r\n")
            ended("play", one)
            ended("play", two)
            print("PASS: Ring 3 programs played on the desktop without running dry", flush=True)

            three = start_app("run record 500 &")
            enter(f"mic allow {three}", f"WOLFOS_AUDIO_MIC pid={three} allowed=1\r\n")
            wait(f"WOLFOS_APP_SAVED pid={three} path=data/record/last.wav bytes=4044")
            ended("record", three)
            # Playing and recording together; consent goes in the middle.
            four = start_app("run record 60000 &")
            enter(f"mic allow {four}", f"WOLFOS_AUDIO_MIC pid={four} allowed=1\r\n")
            # The recording plays back while the second one runs.
            ended("play", start_app("run play data/record/last.wav"))
            enter(f"mic deny {four}", f"WOLFOS_AUDIO_MIC pid={four} allowed=0\r\n")
            ended("record", four, 5)
            time.sleep(0.4)
            five = start_app("run play tone 440 60000 &")
            time.sleep(0.3)
            after = sink.stat().st_size
            enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
            wait("WOLFOS_AUDIO_DESKTOP_OK play_restarts=")
            wait("WOLFOS_AUDIO_IOMMU_ISOLATION ")
            wait("after_permits=0\r\n")
            ended_in = re.search(rf"WOLFOS_APP_EXIT name=play pid={five} exit=(\S+) ", output.decode(errors="replace"))
            if not ended_in or ended_in[1] != "-9":
                raise ValueError("halt did not end the playing program")
            text = output.decode(errors="replace")
            for marker in FORBIDDEN + ("WOLFOS_AUDIO_DEVICE_FAILED", "WOLFOS_DESKTOP_ERROR"):
                if marker in text:
                    raise ValueError(f"forbidden marker {marker}")
            for needed in ("faults_after_shutdown=0", "mappings_revoked=15", "bus_master_left=0", "frames_returned=1",
                           "play_restarts=0 record_restarts=0"):
                if needed not in text:
                    raise ValueError(f"missing {needed}")
            size = sink.stat().st_size
            time.sleep(0.5)
            if sink.stat().st_size != size:
                raise ValueError("the device still plays after halt")
            heard = sounds(sink.read_bytes()[before - before % 4:])
            if len(heard) != 4:
                raise ValueError(f"heard {len(heard)} sounds for 4")
            check_solo(mono(heard[0]))
            both, changed = check_pair(mono(heard[1]))
            check_recorded(heard[2])
            mono(heard[3])
            print(f"PASS: host PCM: {SOLO[1] * 48} solo frames exact; two programs mixed for {both} frames, "
                  f"volume {QUIET} from frame {changed}; {RECORDED} recorded frames played back exactly; halt in mid-tone stopped DMA and returned every frame ({after} bytes)")
        except Exception:
            print(output.decode(errors="replace")[-8000:], file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=10)
            errors = proc.stderr.read()
            if errors:
                print(errors.decode(errors="replace"), file=sys.stderr)


if __name__ == "__main__":
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        sys.exit("usage: qemu_wolfaudio_play_smoke.py WOLFAUDIO_DESKTOP_ISO")
    run(Path(sys.argv[1]))
