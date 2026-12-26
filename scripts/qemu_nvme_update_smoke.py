#!/usr/bin/env python3
"""Isolated signed A/B NVMe update proof with host byte-for-byte validation.

The firmware does not execute the signed fixture bytes. Four separate
boots test staging, a first boot decision, simulated health confirmation
and a stable confirmed decision. A forked copy with one corrupt image
byte must fall back to the old slot. No private key is used at runtime.
"""
from pathlib import Path
import hashlib
import re
import subprocess
import sys
import tempfile

import qemu_nvme_boot_volume_smoke as diskformat

B = diskformat.BLOCK
A_SIG = bytes.fromhex("84c4c76a795ae5ac64b8cacfbbaedcf3a1af9a748ca9af9e5a71e92e237b43bc99ab26aecbcd46d8f4ba9907611528043aca64f44fb712381b6bb237e5fb7d02")
B_SIG = bytes.fromhex("0a0c8f40ec450b87a60fc7e2aeb7533754bcaede36bfd2968ee651bbe7c2ba7d9e6051e4c0235a4b9d060f2869620e956aa929270c390779ae85aae860fe9b05")
EMPTY = (0, 0, 0, bytes(32))


def payload(version, length):
    return bytes((i * 17 + (i >> 8) + version) & 255 for i in range(length))


OLD = payload(7, 4097)
NEW = payload(8, 5003)
GOOD_A = (2, 0, 7, hashlib.sha256(OLD).digest())
B_DIGEST = hashlib.sha256(NEW).digest()


def put_record(disk, copy, generation, active, floor, b_state):
    at = diskformat.RECORD[copy] * B
    record = diskformat.record(generation, active, floor, (GOOD_A, b_state))
    disk[at:at+B] = record + bytes(B-len(record))


def put_image(disk, extent, version, data, signature):
    first, last = extent
    disk[first*B:(last+1)*B] = bytes((last-first+1)*B)
    head = b"WSIS" + bytes((1,0,0,0)) + diskformat.manifest(version, data) + signature
    disk[first*B:first*B+len(head)] = head
    disk[(first+1)*B:(first+1)*B+len(data)] = data


def seed_disk():
    disk = bytearray(diskformat.make_disk())
    disk[diskformat.RECORD[0]*B:(diskformat.RECORD[1]+1)*B] = bytes(2*B)
    put_record(disk, 0, 0, 0, 7, EMPTY)
    put_image(disk, diskformat.SLOT_A, 7, OLD, A_SIG)
    first, last = diskformat.SLOT_B
    disk[first*B:(last+1)*B] = bytes((last-first+1)*B)
    return disk


def expect_phase(before, phase):
    disk = bytearray(before)
    if phase == "stage":
        put_record(disk, 1, 1, 0, 7, EMPTY)
        put_image(disk, diskformat.SLOT_B, 8, NEW, B_SIG)
        put_record(disk, 0, 2, 1, 7, (1, 3, 8, B_DIGEST))
    elif phase == "attempt":
        put_record(disk, 1, 3, 1, 7, (1, 2, 8, B_DIGEST))
    elif phase == "confirm":
        put_record(disk, 0, 4, 1, 8, (2, 0, 8, B_DIGEST))
    elif phase == "fallback":
        put_record(disk, 1, 3, 0, 7, (3, 0, 8, B_DIGEST))
    elif phase != "confirmed":
        raise ValueError(f"unknown phase: {phase}")
    return disk


def validate_trace(log, returncode, phase):
    if returncode != 33 or any(x in log for x in (*diskformat.FORBIDDEN, "WOLFOS_UPDATE_TEST_FAILED")):
        raise ValueError(f"guest failed (exit {returncode})\n{log}")
    expected = {"stage": (13,3), "attempt": (1,1), "confirm": (1,1),
                "confirmed": (0,0), "fallback": (1,1)}[phase]
    rows = re.findall(r"(?m)^WOLFOS_UPDATE_OK phase=(\w+) reads=(\d+) writes=(\d+) flushes=(\d+) production_keys=0 test_key=1\r?$", log)
    if len(rows) != 1 or rows[0][0] != phase or int(rows[0][1]) == 0 or tuple(map(int, rows[0][2:])) != expected:
        raise ValueError(f"wrong update evidence: {rows}\n{log}")

    handoffs = re.findall(r"(?m)^WOLFOS_UPDATE_HANDOFF_OK[^\r\n]*", log)
    expected_handoff = ["WOLFOS_UPDATE_HANDOFF_OK bytes=5003 generation=3 executed=0"] if phase == "attempt" else []
    if handoffs != expected_handoff:
        raise ValueError(f"wrong authenticated handoff evidence: {handoffs}\n{log}")


def boot(iso, path, phase):
    before = path.read_bytes()
    cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
           "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
           "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
           "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
           "-drive", f"file={path},if=none,id=nvm,format=raw",
           "-device", "nvme,serial=wolfos-update-test,drive=nvm"]
    proc = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    log = proc.stdout.decode(errors="replace")
    validate_trace(log + proc.stderr.decode(errors="replace"), proc.returncode, phase)
    actual, want = path.read_bytes(), expect_phase(before, phase)
    if actual != want:
        at = next((i for i, (a,b) in enumerate(zip(actual, want)) if a != b), min(len(actual),len(want)))
        raise ValueError(f"unexpected disk byte at offset {at}, phase {phase}")
    print(f"PASS: {phase}; whole disk matched exactly", flush=True)


def main():
    if len(sys.argv)!=2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_nvme_update_smoke.py NORMAL_UPDATE_ISO")
        return 2
    iso = Path(sys.argv[1])
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-update-") as directory:
            disk = Path(directory)/"update.img"
            disk.write_bytes(seed_disk())
            boot(iso,disk,"stage")
            # Clone the staged disk before spending its first boot attempt.
            corrupt = Path(directory)/"corrupt.img"
            broken = bytearray(disk.read_bytes())
            broken[(diskformat.SLOT_B[0]+1)*B+2] ^= 1
            corrupt.write_bytes(broken)
            boot(iso,corrupt,"fallback")
            for phase in ("attempt","confirm","confirmed"):
                boot(iso,disk,phase)
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"FAIL: {error}")
        return 1
    print("PASS: five QEMU boots, signed stage/verified byte handoff/simulated confirmation and corrupted-image fallback; production trust empty")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
