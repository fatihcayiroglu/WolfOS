#!/usr/bin/env python3
"""The desktop's screen reader is heard (ADR-0460), behind VT-d.

The desktop runs inside the sealed translation proof with QEMU's HDA
controller behind WolfAudio's mixer (ADR-0425). The reader is turned on by its
command, and keys have it say known words. The host records what the device
played, and finds in it, sample for sample and without a gap, what the same
voice makes of these words on the host: in English, and in Turkish at another
speed and volume. Held, it goes on where it was; hushed, it ends. No host
sound device is opened; emulator evidence, no physical one.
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

#: One frame: both sides of a sample.
FRAME = 4
SPEECH = re.compile(r"WOLFOS_DESKTOP_SPEECH ms=(\d+) wait_ms=(\d+) took_ms=(\d+) busy_permille=(\d+) cut=(\d)\r\n")
#: What the reader says of the taskbar, in both languages.
TASKBAR = {"en": "Taskbar, buttons. WolfTerminal, open", "tr": "Görev çubuğu, düğmeler. WolfTerminal, açık"}
#: The most the first sound may be behind the key, and the most of one
#: processor the voice may take while it speaks, emulated.
LATE_MS, BUSY_PERMILLE = 400, 300


def trimmed(pcm):
    """Without the silence around it."""
    frames = [pcm[at:at + FRAME] for at in range(0, len(pcm), FRAME)]
    loud = [at for at, frame in enumerate(frames) if any(frame)]
    if not loud:
        raise ValueError("there is nothing to hear")
    return pcm[loud[0] * FRAME:(loud[-1] + 1) * FRAME]


def find(pcm, part):
    """Where `part` begins in `pcm`, by frames; -1 if it does not."""
    at = pcm.find(part)
    while at % FRAME and at >= 0:
        at = pcm.find(part, at + 1)
    return at


def held(pcm, words):
    """Where `words` stops and how many frames of silence there are before it
    goes on, in a recording of it with one pause."""
    lead = find(pcm, words[:FRAME * 480])
    if lead < 0:
        raise ValueError("the words did not begin")
    same = 0
    while same < len(words) and pcm[lead + same:lead + same + FRAME] == words[same:same + FRAME]:
        same += FRAME
    if same == len(words):
        raise ValueError("it was not held")
    # Silence of its own before the pause counts with the pause.
    at = lead + same
    while at < len(pcm) and not any(pcm[at:at + FRAME]):
        at += FRAME
    rest = words[same:]
    own = 0
    while own < len(rest) and not any(rest[own:own + FRAME]):
        own += FRAME
    if pcm[at:at + len(rest) - own] != rest[own:]:
        raise ValueError(f"it did not go on where it was, {same // FRAME} frames in")
    return same // FRAME, (at - lead - same - own) // FRAME


def heard_first(pcm, words):
    """How many frames of `words` a recording that ends early has."""
    lead = find(pcm, words[:FRAME * 480])
    if lead < 0:
        raise ValueError("the words did not begin")
    same = 0
    while same < len(words) and pcm[lead + same:lead + same + FRAME] == words[same:same + FRAME]:
        same += FRAME
    if any(pcm[lead + same:]):
        raise ValueError("something else was heard after it was hushed")
    return same // FRAME


def said(row):
    """The numbers of a line of the log, checked for what must hold of any."""
    sound, wait, took, busy, cut = map(int, row.groups())
    if busy > BUSY_PERMILLE:
        raise ValueError(f"the voice took {busy / 10}% of a processor")
    return {"ms": sound, "wait": wait, "took": took, "busy": busy, "cut": cut}


def run(iso: Path, voice: Path) -> None:
    def expected(language, speed, volume):
        return trimmed(subprocess.run([str(voice), language, str(speed), str(volume), TASKBAR[language]],
                                      check=True, capture_output=True).stdout)

    with tempfile.TemporaryDirectory(prefix="wolfos-speech-") as tmp:
        root = Path(tmp)
        raw, sink, config, socket = root / "input.raw", root / "output.raw", root / "alsa.conf", root / "qmp.sock"
        # The proof before the desktop starts records it.
        raw.write_bytes(b"".join(struct.pack("<hh", *sample(i)) for i in range(64)) * 200000)
        # As in qemu_wolfaudio_play_smoke.py: files and null plugins only.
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
        deadline = time.monotonic() + 170
        output = bytearray()
        try:
            qmp = Qmp(socket, deadline)

            def wait(marker, start=0):
                wait_for(proc, output, marker.encode(), deadline, start=start)

            def speech(start):
                """The next line about something said."""
                wait("WOLFOS_DESKTOP_SPEECH ", start)
                at = output.index(b"WOLFOS_DESKTOP_SPEECH ", start)
                wait("\r\n", at)
                row = SPEECH.match(output[at:].decode(errors="replace"))
                if not row:
                    raise ValueError(f"unexpected line: {output[at:at + 120]!r}")
                return said(row), at + 1

            def whole(start):
                """The next thing that was said to its end."""
                while True:
                    row, start = speech(start)
                    if not row["cut"]:
                        return row

            def quiet():
                """What was said to the recording, once all of it is there."""
                time.sleep(0.4)
                return sink.read_bytes()

            def enter(line, name="access"):
                start = len(output)
                command(qmp, line)
                wait(f"WOLFOS_DESKTOP_COMMAND name={name}\r\n", start)
                return start

            def taskbar():
                """Have it say the taskbar; the recording's length before."""
                before = sink.stat().st_size
                start = len(output)
                qmp.keys("meta_l-t")
                return before - before % FRAME, start

            def back():
                """To WolfTerminal again, all of it said."""
                start = len(output)
                qmp.keys("esc")
                whole(start)
                quiet()

            wait("WOLFOS_AUDIO_STREAM_OK ")
            wait("WOLFOS_DESKTOP_READY ")
            wait("focus=terminal\r\n")
            start = len(output)
            command(qmp, "layout us")
            wait("WOLFOS_DESKTOP_LAYOUT name=us\r\n", start)
            if b"WOLFOS_DESKTOP_SPEECH" in output:
                raise ValueError("it spoke before it was asked to")
            whole(enter("access reader on"))
            quiet()

            # How long after the key the host has the first sound.
            before, start = taskbar()
            pressed = time.monotonic()
            while True:
                fresh = sink.read_bytes()[before:]
                if any(fresh):
                    first = next(at for at, value in enumerate(fresh) if value) // FRAME
                    behind = (time.monotonic() - pressed) * 1000
                    break
                if time.monotonic() - pressed > 5:
                    raise ValueError("nothing was heard")
                time.sleep(0.002)
            row = whole(start)
            english = expected("en", 100, 100)
            if find(quiet()[before:], english) < 0:
                raise ValueError("the English words are not in what the device played")
            if behind > LATE_MS:
                raise ValueError(f"the first sound came {behind:.0f} ms after the key")
            print(f"PASS: English, {len(english) // FRAME} frames exact and without a gap; heard {behind:.0f} ms after the key "
                  f"({first} frames of silence first), {row['busy'] / 10}% of a processor", flush=True)
            back()

            # Held in the middle, and gone on with.
            before, start = taskbar()
            time.sleep(0.7)
            qmp.keys("meta_l-p")
            time.sleep(1.2)
            qmp.keys("meta_l-p")
            longer = whole(start)["took"] - row["took"]
            # The device rests when nothing plays, so the recording has less
            # of the pause than there was.
            at, gap = held(quiet()[before:], english)
            if longer < 800:
                raise ValueError(f"held for {longer} ms only")
            print(f"PASS: held after {at} frames for {longer} ms ({gap} frames recorded), and gone on with at the very next", flush=True)
            back()

            # Hushed by Ctrl.
            before, start = taskbar()
            time.sleep(0.7)
            qmp.keys("ctrl")
            row, _ = speech(start)
            if not row["cut"]:
                raise ValueError("it was not hushed")
            frames = heard_first(quiet()[before:], english)
            if frames >= len(english) // FRAME:
                raise ValueError("all of it was heard")
            print(f"PASS: hushed after {frames} frames of {len(english) // FRAME}", flush=True)
            back()

            for line in ("access voice tr", "access speed 200", "access volume 50"):
                start = enter(line)
            whole(start)
            quiet()
            before, start = taskbar()
            row = whole(start)
            turkish = expected("tr", 200, 50)
            if find(quiet()[before:], turkish) < 0:
                raise ValueError("the Turkish words are not in what the device played")
            print(f"PASS: Turkish at 200% speed and 50% volume, {len(turkish) // FRAME} frames exact, {row['busy'] / 10}% of a processor", flush=True)
            back()

            start = enter("halt", "halt")
            wait("WOLFOS_DESKTOP_HALT\r\n", start)
            wait("WOLFOS_AUDIO_DESKTOP_OK play_restarts=")
            wait("after_permits=0\r\n")
            text = output.decode(errors="replace")
            for marker in FORBIDDEN + ("WOLFOS_AUDIO_DEVICE_FAILED", "WOLFOS_DESKTOP_ERROR"):
                if marker in text:
                    raise ValueError(f"forbidden marker {marker}")
            for needed in ("faults_after_shutdown=0", "mappings_revoked=15", "bus_master_left=0", "frames_returned=1", "play_restarts=0"):
                if needed not in text:
                    raise ValueError(f"missing {needed}")
            for words in ("Taskbar, buttons", "Görev"):
                if words in text:
                    raise ValueError("what was said is in the log")
            print("PASS: the device was returned after it, and no word is in the log")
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
    if len(sys.argv) != 3 or not all(Path(path).is_file() for path in sys.argv[1:]):
        sys.exit("usage: qemu_desktop_speech_smoke.py WOLFAUDIO_DESKTOP_ISO SPEECH_PCM")
    run(Path(sys.argv[1]), Path(sys.argv[2]))
