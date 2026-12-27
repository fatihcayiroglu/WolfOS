#!/usr/bin/env python3
"""WolfAudio HDA discovery and host-recorded PCM; QEMU evidence only."""
import argparse
import os
from pathlib import Path
import re
import select
import struct
import subprocess
import tempfile
import time
import wave

FIXTURES = {
    "absent": (None, None, None, None, 0),
    "empty": ("intel-hda", None, None, None, 0),
    "output": ("intel-hda", "hda-output", 0, 0x1af40011, 2),
    "duplex": ("ich9-intel-hda", "hda-duplex", 3, 0x1af40022, 4),
    "micro": ("ich9-intel-hda", "hda-micro", 1, 0x1af40032, 4),
    "playback": ("ich9-intel-hda", "hda-output", 0, 0x1af40011, 2),
}
PCI = re.compile(r"WOLFOS_AUDIO_PCI vendor=0x8086 device=(0x[0-9a-f]{4}) bar=(0x[0-9a-f]+) bus_master=0")
PLAY = re.compile(r"WOLFOS_AUDIO_PLAYBACK_OK rate=48000 bits=16 channels=2 ring_bytes=8192 positions=([0-9]+) mixed_streams=2 gains_q8=192,96 master_q8=224 frames_returned=3 bus_master=0 isolated=1")
FORBIDDEN = ("WOLFOS_PANIC", "WOLFOS_AUDIO_ERROR", "WOLFOS_AUDIO_TEST_FAILED", "WOLFOS_PMM_AUDIT_FAILED")


def validate_trace(log, rc, mode):
    if rc != 33 or any(x in log for x in FORBIDDEN):
        raise ValueError(f"guest did not pass ({rc})\n{log}")
    rows = log.splitlines()
    marks = [row for row in rows if row.startswith("WOLFOS_AUDIO_")]
    if rows.count("WOLFOS_BOOT_OK") != 1 or not marks or rows.index(marks[-1]) > rows.index("WOLFOS_BOOT_OK"):
        raise ValueError("missing or misordered boot evidence")
    if len([r for r in rows if r.startswith("WOLFOS_PMM_AUDIT_OK ")]) != 1:
        raise ValueError("missing PMM audit")
    controller, codec, address, vendor, widgets = FIXTURES[mode]
    expected = []
    if controller:
        pci = PCI.fullmatch(marks[0])
        device = "0x2668" if controller == "intel-hda" else "0x293e"
        if not pci or pci[1] != device or not int(pci[2], 16) or int(pci[2], 16) % 4096:
            raise ValueError("wrong HDA PCI function or BAR")
        expected.append(marks[0])
        mask = 0 if codec is None else 1 << address
        expected.append(f"WOLFOS_AUDIO_CONTROLLER version=1.0 inputs=4 outputs=4 codecs={mask:#06x} dma=0")
        if codec:
            expected.append(f"WOLFOS_AUDIO_CODEC address={address} vendor={vendor:#010x} revision=0x00100101 groups=1 widgets={widgets}")
            expected.append(f"WOLFOS_AUDIO_ROUTE codec={address} direction=playback group=1 converter=2 pin=3 rate=48000 bits=16 channels=2 started=0")
            if widgets == 4:
                expected.append(f"WOLFOS_AUDIO_ROUTE codec={address} direction=capture group=1 converter=4 pin=5 rate=48000 bits=16 channels=2 started=0")
    if mode == "playback":
        if len(marks) <= len(expected):
            raise ValueError("missing playback proof")
        m = PLAY.fullmatch(marks[len(expected)])
        if not m or int(m[1]) < 2:
            raise ValueError("incomplete PCM DMA evidence")
        expected.append(marks[len(expected)])
    expected.append(f"WOLFOS_AUDIO_OK present={int(controller is not None)} codecs={int(codec is not None)} bus_master=0 dma=0")
    if marks != expected:
        raise ValueError(f"wrong HDA evidence\nexpected {expected}\ngot {marks}")


def source(i):
    i %= 64
    return (i - 32) * 192, ((i * 13) % 64 - 32) * 128


def sample(i):
    # Independent fixed-point reference for two sources then master volume.
    # Avoid Python floor division on negative values: Rust truncates to zero.
    def truncate(n):
        return (abs(n) // 65536) * (-1 if n < 0 else 1)
    return tuple(max(-32768, min(32767, truncate((a * 192 + b * 96) * 224)))
                 for a, b in zip(source(i), source(i * 3 + 17)))


def validate_pcm(path):
    """Require two full 8192-byte ring traversals of the exact stereo PCM.
    Permit only all-zero backend padding outside the contiguous pattern."""
    if path.stat().st_size > 1024 * 1024:
        raise ValueError("unbounded capture")
    with wave.open(str(path), "rb") as wav:
        if (wav.getnchannels(), wav.getsampwidth(), wav.getframerate(), wav.getcomptype()) != (2, 2, 48000, "NONE"):
            raise ValueError("wrong WAV format")
        count = wav.getnframes()
        raw = wav.readframes(count)
        if len(raw) != count * 4:
            raise ValueError("truncated WAV data")
    return validate_pcm_raw(raw)


def validate_pcm_raw(raw):
    if len(raw) > 1024 * 1024 or len(raw) % 4:
        raise ValueError("invalid raw stereo PCM size")
    frames = list(struct.iter_unpack("<hh", raw))
    # Backend may prepend/append silence, but no nonzero samples may be
    # discarded. Derive phase from the first nonzero signed stereo pair.
    indices = {sample(i): i for i in range(64)}
    first = next((i for i, value in enumerate(frames) if value != (0, 0)), None)
    if first is None or frames[first] not in indices:
        raise ValueError("no test signal or wrong first stereo pair")
    phase = indices[frames[first]]
    end = first
    while end < len(frames) and frames[end] == sample(phase + end - first):
        end += 1
    if end - first < 4096 or any(value != (0, 0) for value in frames[end:]):
        raise ValueError("insufficient or corrupted PCM")
    return end - first


def command(iso):
    return ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-nic", "none", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]


def fixture(iso, mode, output=None):
    controller, codec, address, _, _ = FIXTURES[mode]
    cmd = command(iso)
    if controller:
        backend = "none,id=audio"
        if output:
            backend = f"wav,id=audio,path={output},out.frequency=48000,out.channels=2,out.format=s16"
        cmd += ["-audiodev", backend, "-device", controller]
        if codec:
            mixer = ",mixer=off" if codec == "hda-output" else ""
            cmd += ["-device", f"{codec},audiodev=audio,cad={address}{mixer}"]
    proc = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    validate_trace((proc.stdout + proc.stderr).decode(errors="replace"), proc.returncode, mode)
    if output:
        frames = validate_pcm(output)
        print(f"PASS: {mode}: {frames} contiguous host-recorded PCM frames match exactly", flush=True)
    else:
        print(f"PASS: {mode}: discovered only expected HDA routes; no DMA", flush=True)


def validate_duplicate(log):
    rows = log.splitlines()
    marks = [r for r in rows if r.startswith("WOLFOS_AUDIO_")]
    if marks != ["WOLFOS_AUDIO_ERROR reason=ambiguous_controller", "WOLFOS_AUDIO_TEST_FAILED"]:
        raise ValueError("duplicate controller not refused exactly")
    if "WOLFOS_BOOT_OK" in rows or "WOLFOS_PANIC" in log:
        raise ValueError("duplicate controller passed or panicked")


def duplicate_controller(iso):
    cmd = command(iso) + ["-audiodev", "none,id=audio", "-device", "intel-hda", "-device", "ich9-intel-hda"]
    proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    out = bytearray()
    try:
        deadline = time.monotonic() + 45
        while b"WOLFOS_AUDIO_TEST_FAILED\r\n" not in out and b"WOLFOS_AUDIO_TEST_FAILED\n" not in out:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([proc.stdout], [], [], remaining)[0]:
                raise TimeoutError("duplicate controller was not refused")
            chunk = os.read(proc.stdout.fileno(), 4096)
            if not chunk:
                raise ValueError("guest exited before rejection")
            out.extend(chunk)
            if len(out) > 2_000_000:
                raise ValueError("excessive duplicate fixture output")
        validate_duplicate(out.decode(errors="replace"))
        if proc.poll() is not None:
            raise ValueError("unexpected guest exit")
        print("PASS: ambiguous HDA controllers refused before mapping or DMA", flush=True)
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("discovery", type=Path)
    parser.add_argument("playback", type=Path)
    args = parser.parse_args()
    try:
        for mode in ("absent", "empty", "output", "duplex", "micro"):
            fixture(args.discovery, mode)
        duplicate_controller(args.discovery)
        with tempfile.TemporaryDirectory(prefix="wolfos-audio-") as tmp:
            fixture(args.playback, "playback", Path(tmp) / "capture.wav")
    except (OSError, ValueError, TimeoutError, subprocess.TimeoutExpired, wave.Error, EOFError) as exc:
        print(f"FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
