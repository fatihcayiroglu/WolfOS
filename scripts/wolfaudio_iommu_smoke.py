#!/usr/bin/env python3
"""HDA input and mixed output DMA behind each QEMU remapper, with host PCM.

No physical microphone is opened: ALSA file/null plugins supply a bounded
synthetic signed stereo fixture, with polling disabled. The separate none
backend must produce silence. Both must check all three captures in the
guest and the shared domain's bypass/revocation + teardown proof. For
nonzero input the host file sink also checks actual remapped mixer output.
"""
import argparse
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile

import amdvi_driver_proof as amdvi
from qemu_wolfaudio_smoke import sample as mixed_sample

PAGE = 4096
IOVA = 0x40_0000_0000
FRAMES = 15
REVOKED = 2
DRIVER = re.compile(
    r"(?m)^WOLFOS_AUDIO_IOMMU_DRIVER_OK rate=48000 bits=16 channels=2 "
    r"source=(silence|pattern) positions=([0-9]+) validated_frames=6144 output_positions=([0-9]+) mixed_streams=2 gains_q8=192,96 master_q8=224 controller_was_enabled=1 "
    r"mapped=15 read_only=8 write_only=7 read_write=0 faults_during_io=0\r?$"
)
API = re.compile(
    r"(?m)^WOLFOS_AUDIO_API_OK source=(silence|pattern) playback_frames=4096 "
    r"capture_frames=4096 gain=50 duplex=1 guard_stop=1 backpressure=1 copy_fault=1 "
    r"revoked_running=1 peer_running=1 purged=1 fresh_handle=1 muted_window=1\r?$"
)
PLAYED, RESUMED = 48000, 4096  # frames, as in wolfaudio_hda_stream.rs
STREAM = re.compile(
    r"(?m)^WOLFOS_AUDIO_STREAM_OK source=(silence|pattern) programs=3 volumes=100,100,50 "
    rf"played={PLAYED} resumed={RESUMED} laps=([0-9]+) underruns=0 recorded=([0-9]+) "
    r"slow_reader_drops=([0-9]+) revoked_one=1 recorded_after_revoke=1 dry=1 stall_restarts=2 purged=1\r?$"
)
BDF = r"00:([0-9a-f]{2})\.([0-7])"
BEGIN = re.compile(
    rf"(?m)^WOLFOS_AUDIO_IOMMU_BEGIN bdf={BDF} unit=0x[0-9a-f]+ "
    r"version=0x[0-9a-f]+ cap=0x[0-9a-f]+ ecap=0x[0-9a-f]+ mgaw=([0-9]+) "
    r"scope=(?:device|include_all) domain=1 iova_base=(0x[0-9a-f]+) "
    r"other_bus_masters_stopped=[0-9]+ fault_records=([0-9]+)\r?$"
)
OK = re.compile(
    rf"(?m)^WOLFOS_AUDIO_IOMMU_OK bdf={BDF} sid=(0x[0-9a-f]{{4}}) "
    r"canary=(0x[0-9a-f]+) bypass_fault=1 bypass_reason=5 bypass_status=0x[0-9a-f]+ "
    r"bypass_overflow=[01] canary_intact=1 read_after_fault=1 revoked_iova=(0x[0-9a-f]+) "
    r"revoke_fault=1 revoke_status=0x[0-9a-f]+ revoke_overflow=[01] revoked_frame_intact=1 "
    r"faults_after_shutdown=0 mappings_revoked=15 te=0 bus_master_left=0 frames_returned=1 "
    r"tables_returned=1 unmapped=1\r?$"
)
ISOLATION = re.compile(
    rf"(?m)^WOLFOS_AUDIO_IOMMU_ISOLATION bdf={BDF} before=000000 "
    r"live=110111 live_permits=0 live_missing=interrupt_remapping_enabled "
    r"gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 "
    r"iotlb_queued=15 iotlb_register=15 iec_queued=1 remapping_off=1 "
    r"iqa_latched=[01] after=[01]00000 after_permits=0\r?$"
)
FORBIDDEN = ("WOLFOS_AUDIO_IOMMU_ERROR", "WOLFOS_AUDIO_IOMMU_TEST_FAILED",
             "WOLFOS_AUDIO_AMDVI_ERROR", "WOLFOS_AUDIO_AMDVI_TEST_FAILED",
             "WOLFOS_AUDIO_IOMMU_FAULT_MISMATCH", "WOLFOS_AUDIO_IOMMU_FRAMES_KEPT",
             "WOLFOS_AUDIO_AMDVI_FRAMES_KEPT", "WOLFOS_PANIC",
             "WOLFOS_PMM_AUDIT_FAILED", "WOLFOS_EXCEPTION_DE", "WOLFOS_EXCEPTION_UD",
             "WOLFOS_EXCEPTION_DF", "WOLFOS_EXCEPTION_GP", "WOLFOS_EXCEPTION_PF")


def one(pattern, output, label):
    matches = list(pattern.finditer(output))
    if len(matches) != 1:
        raise ValueError(f"expected one {label}, got {len(matches)}")
    return matches[0]


def check_driver(line, source):
    if line.group(1) != source or int(line.group(2)) < 2 or int(line.group(3)) < 2:
        return f"expected complete capture from {source}"
    return None


def validate(output, backend, source):
    for marker in FORBIDDEN:
        if marker in output:
            raise ValueError(f"forbidden marker {marker}")
    driver = one(DRIVER, output, "driver")
    api = one(API, output, "service-to-HDA proof")
    if api.group(1) != source:
        raise ValueError("wrong service capture source")
    stream = one(STREAM, output, "continuous stream proof")
    laps, recorded, dropped = map(int, stream.group(2, 3, 4))
    # 48000 frames are 7.8 laps of the 6144-frame ring, less what it holds.
    if stream.group(1) != source or laps < 6 or recorded < PLAYED // 2 or dropped < 1:
        raise ValueError("incomplete continuous stream proof")
    error = check_driver(driver, source)
    if error:
        raise ValueError(error)
    if backend == "amdvi":
        spec = amdvi.Driver("AUDIO", "hda", FRAMES, REVOKED, DRIVER,
                            lambda line: check_driver(line, source))
        error = amdvi.check_evidence(spec, output)
        if error:
            raise ValueError(error)
        begin = one(spec.begin, output, "AMD-Vi begin")
        ok = one(spec.ok, output, "AMD-Vi teardown")
    elif backend == "vtd":
        begin = one(BEGIN, output, "VT-d begin")
        ok = one(OK, output, "VT-d teardown")
        isolation = one(ISOLATION, output, "VT-d isolation")
        if not begin.start() < driver.start() < ok.start() < isolation.start():
            raise ValueError("VT-d proof out of order")
        if begin.group(1, 2) != ok.group(1, 2) or begin.group(1, 2) != isolation.group(1, 2):
            raise ValueError("different PCI functions")
        dev, func = int(begin.group(1), 16), int(begin.group(2))
        if int(ok.group(3), 16) != dev * 8 + func:
            raise ValueError("wrong fault requester")
        if int(begin.group(3)) < 48 or int(begin.group(4), 16) != IOVA or int(begin.group(5)) < 1:
            raise ValueError("wrong translation geometry")
        canary = int(ok.group(4), 16)
        if not 0 < canary < (512 << 20) or canary % PAGE:
            raise ValueError("invalid canary")
        if int(ok.group(5), 16) != IOVA + REVOKED * PAGE:
            raise ValueError("wrong revoked address")
        ok = isolation
    else:
        raise ValueError("unknown backend")
    codec = one(re.compile(r"(?m)^WOLFOS_AUDIO_CODEC address=0 vendor=0x1af40021 "
                           r"revision=0x00100101 groups=1 widgets=4\r?$"), output, "duplex codec")
    capture = one(re.compile(r"(?m)^WOLFOS_AUDIO_ROUTE codec=0 direction=capture "
                             r"group=1 converter=4 pin=5 rate=48000 bits=16 channels=2 started=0\r?$"),
                  output, "input route")
    audit = one(re.compile(r"(?m)^WOLFOS_PMM_AUDIT_OK .+\r?$"), output, "PMM audit")
    boot = one(re.compile(r"(?m)^WOLFOS_BOOT_OK\r?$"), output, "boot")
    if not begin.start() < codec.start() < capture.start() < api.start() < stream.start() < driver.start() < ok.start() < audit.start() < boot.start():
        raise ValueError("capture, teardown or PMM evidence out of order")


def sample(i):
    i %= 64
    return ((i - 32) * 192, ((i * 13) % 64 - 32) * 128)


def service_sample(index):
    page, frame = divmod(index, 1024)
    left, right = sample(frame)
    return ((left + 8192 * page) // 2, (right - 4096 * page) // 2)


def tone(program, i):
    def ramp(step, period, scale):
        return (i * step % period - period // 2) * scale
    return ((ramp(7, 12289, 1), ramp(1, 8191, 1)),
            (ramp(3, 4099, 1), ramp(5, 6007, 1)),
            (ramp(1, 977, 8), ramp(11, 1999, 1)))[program]


def mixed_programs(i):
    """Three programs, the third at half volume, rounded towards zero."""
    one, two, three = (tone(p, i) for p in range(3))
    return tuple(a + b + int(c / 2) for a, b, c in zip(one, two, three))


def skip_silence(frames, at):
    while at < len(frames) and frames[at] == (0, 0):
        at += 1
    return at


def validate_stream_pcm(frames, at):
    """One unbroken second of three mixed programs, silence, then the first
    program alone, and nothing else. Every frame once and in order."""
    for name, length, pattern in (("mixed programs", PLAYED, mixed_programs),
                                  ("resumed program", RESUMED, lambda i: tone(1, i))):
        at = skip_silence(frames, at)
        for i in range(length):
            if at + i >= len(frames) or frames[at + i] != pattern(i):
                raise ValueError(f"{name}: frame {i} is missing, repeated or wrong")
        at += length
        if at < len(frames) and frames[at] != (0, 0):
            raise ValueError(f"{name}: no silence after the end")
    if skip_silence(frames, at) != len(frames):
        raise ValueError("unexpected PCM after the last program")


def validate_api_pcm(raw):
    """Keep the original >=4096 mixed-frame gate and require a distinct
    subsequent four-page guarded window, exactly once and in order, and
    after it the continuous programs of `validate_stream_pcm`.
    No unexplained nonzero samples, including after the muted window,
    are accepted."""
    if len(raw) > 2 * 1024 * 1024 or len(raw) % 4:
        raise ValueError("invalid raw stereo PCM size")
    frames = list(struct.iter_unpack("<hh", raw))
    def segment(start, pattern, minimum):
        while start < len(frames) and frames[start] == (0, 0):
            start += 1
        indices = {pattern(i): i for i in range(64)}
        if start == len(frames) or frames[start] not in indices:
            raise ValueError("missing or wrong PCM segment")
        phase = indices[frames[start]]
        end = start
        while end < len(frames) and frames[end] == pattern(phase + end - start):
            end += 1
        if end - start < minimum:
            raise ValueError("insufficient or corrupted PCM segment")
        return end, end - start
    end, mixed = segment(0, mixed_sample, 4096)
    while end < len(frames) and frames[end] == (0, 0):
        end += 1
    expected = [service_sample(i) for i in range(4096)]
    if frames[end:end + len(expected)] != expected:
        raise ValueError("missing, reordered, replayed or corrupted service PCM")
    end += len(expected)
    if frames[end:end + 1] != [(0, 0)]:
        raise ValueError("unexpected PCM after guarded service window")
    validate_stream_pcm(frames, end)
    return mixed, len(expected)


def fixture(iso, backend, source):
    with tempfile.TemporaryDirectory(prefix="wolfos-hda-input-") as tmp:
        root = Path(tmp)
        serial = root / "serial.log"
        env = os.environ.copy()
        if source == "pattern":
            raw, config = root / "input.raw", root / "alsa.conf"
            sink = root / "output.raw"
            raw.write_bytes(b"".join(struct.pack("<hh", *sample(i)) for i in range(64)) * 20000)
            # These paths are created by tempfile, never user-supplied;
            # do not open "default", hardware cards or a real microphone.
            config.write_text(f'pcm.wolf_fixture {{ type file slave.pcm {{ type null }} '
                              f'file "/dev/null" infile "{raw}" format "raw" }}\n'
                              f'pcm.wolf_sink {{ type file slave.pcm {{ type null }} file "{sink}" format "raw" }}\n')
            env["ALSA_CONFIG_PATH"] = str(config)
            audio = ("alsa,id=audio,in.dev=wolf_fixture,out.dev=wolf_sink,in.frequency=48000,"
                     "in.channels=2,in.format=s16,in.try-poll=off,in.period-length=10000,in.buffer-length=40000,"
                     "out.frequency=48000,out.channels=2,out.format=s16,out.try-poll=off,"
                     "out.period-length=10000,out.buffer-length=40000")
        else:
            audio = "none,id=audio"
        args = ["-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on", "-nic", "none"]
        if backend == "amdvi":
            args = ["-device", "amd-iommu,intremap=on", "-device", "edu", "-nic", "none"]
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp",
               "1" if backend == "amdvi" else "2", "-vga", "std",
               "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", f"file:{serial}",
               "-display", "none", "-monitor", "none", "-no-reboot",
               "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"] + args + [
               "-audiodev", audio, "-device", "ich9-intel-hda",
               "-device", "hda-duplex,audiodev=audio,mixer=off,cad=0"]
        try:
            result = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True,
                                    timeout=90, env=env)
        except subprocess.TimeoutExpired as exc:
            print(serial.read_text(errors="replace") if serial.exists() else "")
            raise ValueError(f"{backend}/{source}: timed out") from exc
        output = serial.read_text(errors="replace") if serial.exists() else ""
        if result.returncode != 33:
            raise ValueError(f"{backend}/{source}: QEMU exit {result.returncode}\n{output}\n"
                             + result.stderr.decode(errors="replace"))
        try:
            validate(output, backend, source)
        except ValueError:
            print(output)
            raise
        mixed = ""
        if source == "pattern":
            if not sink.is_file() or sink.stat().st_size > 2 * 1024 * 1024:
                raise ValueError("missing or oversized translated playback capture")
            old_frames, api_frames = validate_api_pcm(sink.read_bytes())
            mixed = f", {old_frames} mixed + {api_frames} service + {PLAYED + RESUMED} continuous exact output frames"
        print(f"PASS: {backend}/{source}: 6144 original + 4096 service exact input frames{mixed}, DMA denial/revocation, reclaimed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso_vtd", type=Path)
    parser.add_argument("iso_amdvi", type=Path)
    parser.add_argument("--only", choices=[f"{b}/{s}" for b in ("vtd", "amdvi") for s in ("silence", "pattern")],
                        help="run one of the four guests; the gate runs all")
    args = parser.parse_args()
    for backend, iso in (("vtd", args.iso_vtd), ("amdvi", args.iso_amdvi)):
        for source in ("silence", "pattern"):
            if args.only in (None, f"{backend}/{source}"):
                fixture(iso, backend, source)


if __name__ == "__main__":
    main()
