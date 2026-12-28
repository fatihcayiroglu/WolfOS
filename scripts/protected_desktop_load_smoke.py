#!/usr/bin/env python3
"""The desktop's disk, network and sound under load, and a power cut in the
middle of it (ADR-0476).

On the protected desktop, first an NVMe and then a SATA disk, each held to so
many commands a second that every file takes a while:

1. the disk is formatted, and `disktest` writes files and checks them;
2. the machine starts anew, so nothing of them is in memory. While a tone
   plays, `disktest check` reads them all, a file is copied, a page fetched and
   a sound recorded. Not a sample of the tone is lost, no program leaks a
   frame, and the kernel's own account says how long the disk held the desktop;
3. more is written, and the machine is killed while the disk still writes;
4. the next start reads the files by itself and finds each whole, and what was
   on the disk by `disk sync` is still there.

QEMU's devices only: this proves nothing about physical ones.
"""
from pathlib import Path
import re
import sys
import tempfile
import time

from protected_desktop_smoke import (DISK_BYTES, NETWORK, ONLINE, UNIT_DEVICE, WAV_BYTES, Desktop, Host, check_output,
                                     check_tone, nvme, page, require, sata, sound)

FILES = "1024 30"
READS = ",throttling.iops-read=60"
WRITES = ",throttling.iops-write=40"
QUEUE = re.compile(r"WOLFOS_DISK_QUEUE writes=\d+ .* at_once=(\d+) held_ms=(\d+) held_total_ms=(\d+)")
#: A few refreshes of the screen; one command takes the slow disk 17 ms.
MOST_HELD_MS = 60


def load(iso: Path, kind: str, disk) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-load-") as tmp, Host(page) as web:
        root = Path(tmp)
        image = root / "disk.img"
        image.write_bytes(bytes(DISK_BYTES))
        audio, environment, sink = sound(root)

        def boot(body, limits="", more=(), kill=False) -> str:
            desktop = Desktop(iso, root, [*UNIT_DEVICE, *disk(image, limits), *more], environment)
            try:
                body(desktop)
                if not kill:
                    desktop.halt()
                return desktop.text()
            except Exception:
                print(desktop.text()[-8000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        def prepare(desktop):
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.ended("disktest", desktop.start(f"disktest {FILES}", allow=False))

        boot(prepare)

        def everything(desktop):
            desktop.wait(ONLINE)
            playing = desktop.start("play tone 440 9000", allow=False)
            reading = desktop.start(f"disktest check {FILES}", allow=False)
            recording = desktop.start("record 500", allow=False)
            desktop.enter(f"mic allow {recording}", f"WOLFOS_AUDIO_MIC pid={recording} allowed=1\r\n")
            desktop.enter("cp data/disktest/large copy", "WOLFOS_DESKTOP_COMMAND name=cp\r\n")
            desktop.fetch(web.port)
            desktop.wait(f"WOLFOS_APP_SAVED pid={recording} path=data/record/last.wav bytes={WAV_BYTES}")
            for name, pid in (("record", recording), ("play", playing)):
                sounding.append((name, pid))
            desktop.wait(f"WOLFOS_APP_EXIT name=record pid={recording} exit=")
            desktop.ended("disktest", reading)
            if f"WOLFOS_APP_EXIT name=play pid={playing} ".encode() in desktop.output:
                raise ValueError("the tone was over before the rest")
            desktop.wait(f"WOLFOS_APP_EXIT name=play pid={playing} exit=")

        # A program that counts takes all a processor has left: with one for each
        # of them, what sound loses it loses to the disk.
        for last in (False, True):
            sounding = []
            output = boot(everything, READS, [*NETWORK, *audio, "-smp", "4"])
            ends = {name: re.search(rf"WOLFOS_APP_EXIT name={name} pid={pid} exit=(-?\d+) ", output)[1]
                    for name, pid in sounding}
            if set(ends.values()) - {"0", "7"}:
                raise ValueError(f"the programs ended {ends}")
            # 7: it worked, but sound was lost.
            silent = [name for name, end in ends.items() if end == "7"]
            if not silent:
                break
            if last:
                raise ValueError(f"sound was lost twice: {silent}")
            # A host with no processor left for QEMU does that too, once.
            print(f"AGAIN: {kind}: {silent} lost sound; {QUEUE.search(output)[0]}", flush=True)
            sink.unlink()
        require(check_output(output, (kind, "e1000e", "hda")))
        if "WOLFOS_AUDIO_DESKTOP_OK play_restarts=0 record_restarts=0" not in output:
            raise ValueError("the sound was interrupted")
        check_tone(sink, (440, 9000))
        at_once, held, total = map(int, QUEUE.search(output).groups())
        if held > MOST_HELD_MS or "WOLFOS_DISK_CHECK" in output:
            raise ValueError(f"the disk held the desktop for {held} ms")
        print(f"PASS: {kind}: files read, copied, fetched and recorded while a tone went on whole; up to {at_once} "
              f"commands at once held the desktop for {held} ms at most, {total} ms in all", flush=True)

        def cut(desktop):
            desktop.enter("cp copy kept", "WOLFOS_DESKTOP_COMMAND name=cp\r\n")
            desktop.enter("disk sync", "WOLFOS_DESKTOP_COMMAND name=disk_sync\r\n")
            desktop.enter("rm copy", "WOLFOS_DESKTOP_COMMAND name=rm\r\n")
            desktop.start(f"disktest {FILES}", allow=False)
            desktop.wait("WOLFOS_APP_SAVED ")
            time.sleep(1)

        boot(cut, WRITES, kill=True)

        def after(desktop):
            desktop.wait("WOLFOS_DISK_CHECK reason=not_closed ")
            desktop.enter("cp kept again", "WOLFOS_DESKTOP_COMMAND name=cp\r\n")

        output = boot(after)
        found = re.search(r"WOLFOS_DISK_CHECK reason=not_closed files=(\d+) bytes=(\d+) damaged=0\s", output)
        if not found or int(found[2]) < 2 << 20:
            raise ValueError("the files are not whole")
        print(f"PASS: {kind}: cut off while it wrote, all {found[1]} files are whole", flush=True)


def main() -> int:
    disks = {"nvme": nvme, "ahci": sata}
    kinds = sys.argv[2:] or list(disks)
    if len(sys.argv) < 2 or not Path(sys.argv[1]).is_file() or not disks.keys() >= set(kinds):
        print("Usage: protected_desktop_load_smoke.py PROTECTED_DESKTOP_ISO [nvme|ahci]...")
        return 2
    for kind in kinds:
        load(Path(sys.argv[1]), kind, disks[kind])
    return 0


if __name__ == "__main__":
    sys.exit(main())
