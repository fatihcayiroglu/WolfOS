#!/usr/bin/env python3
"""The desktop keeps its files on an NVMe or SATA disk behind VT-d (ADR-0434).

One 8 MiB image goes through four boots of the same ISO, typed at over QMP:

1. blank: found and left alone, formatted on `disk format`, written to;
2. mounted again; more is written, and QEMU is killed without a warning;
3. mounted after the kill, whole by `disk check`; QEMU's disk then refuses
   one write, the command fails, and the next one works;
4. mounted and whole again, with every file but the refused one.

Boots 1, 3 and 4 end with `halt`, after which the sealed VT-d proof runs its
denied-DMA probes on the same live controller and shuts it down. What the
image holds decides, not only what the kernel says. This proves nothing
about a physical disk.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

import vtd_driver_proof as vtd
from amdvi_driver_proof import COMMON_FORBIDDEN, Driver
from qemu_desktop_session_smoke import Qmp, wait_for

DISK_BYTES = 8 << 20
SECTORS = DISK_BYTES // 512
SERIAL = "WOLFDESK"
COUNTS = re.compile(r"(?m)^WOLFOS_DISK_DESKTOP_OK reads=(\d+) writes=(\d+) through=(\d+) flushes=(\d+) refused=(\d+) cancelled=(\d+)\r?$")
FILES = re.compile(r"(?m)^WOLFOS_DESKTOP_FILES volume=wolffs storage=(ram|disk) generation=(\d+) files=(\d+) free_kib=\d+\r?$")
MAPPED = r"mapped=(\d+) read_only=(\d+) write_only=(\d+) read_write=(\d+) faults_during_io=0\r?$"
CHECK = "WOLFOS_DESKTOP_COMMAND name=disk_check"


KEYS = {" ": "spc", ".": "dot", "/": "slash", ">": "shift-dot"}


def check_nvme(line: re.Match) -> str | None:
    if int(line[1]) != SECTORS:
        return f"namespace of {line[1]} blocks, want {SECTORS}"
    if tuple(map(int, line.groups()[-4:])) != (14, 5, 8, 1):
        return "want 14 frames: two submission queues and three pages written from read-only, eight write-only, one both"
    return None


def check_ahci(line: re.Match) -> str | None:
    if line[1] != SERIAL or int(line[2]) != SECTORS:
        return f"disk {line[1]!r} of {line[2]} sectors, want {SERIAL!r} of {SECTORS}"
    if tuple(map(int, line.groups()[-4:])) != (12, 4, 6, 2):
        return "want 12 frames: the tables and three pages written from read-only, six write-only, two both"
    return None


NVME = Driver("NVME", "nvme", 14, 6, re.compile(
    r"(?m)^WOLFOS_NVME_IOMMU_DESKTOP_OK blocks=(\d+) admin_commands=\d+ io_commands=(\d+) shutdown=1 "
    r"controller_was_enabled=[01] " + MAPPED), check_nvme)
AHCI = Driver("AHCI", "ahci", 12, 4, re.compile(
    r'(?m)^WOLFOS_AHCI_IOMMU_DESKTOP_OK version=0x[0-9a-f]{8} serial="([^"]*)" s64a=1 implemented=0x[0-9a-f]+ '
    r"atapi_ports=\d+ blocks=(\d+) disk_port=\d+ io_commands=(\d+) stopped=1 ahci_mode_was_on=[01] " + MAPPED), check_ahci)
KINDS = {"nvme": NVME, "ahci": AHCI}
FORBIDDEN = ("WOLFOS_DISK_FAILED", "WOLFOS_DESKTOP_ERROR", "WOLFOS_DESKTOP_UNAVAILABLE", "_IOMMU_TEST_FAILED",
             "name=disk_check_damaged") + COMMON_FORBIDDEN


def check_mount(kind: str, output: str, files: int | None) -> str | None:
    """The disk was found once and its volume mounted with `files` files, or
    not at all for None."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    found = re.findall(r"(?m)^WOLFOS_DISK_FOUND .*?(?=\r?$)", output)
    if found != [f"WOLFOS_DISK_FOUND bus={kind} sectors={SECTORS} dma=1"]:
        return f"disks found: {found}"
    mounts = FILES.findall(output)
    if len(mounts) != 1:
        return f"{len(mounts)} volume lines, want one"
    storage, _, count = mounts[0]
    if files is None:
        if storage != "ram" or "WOLFOS_DISK_NOT_MOUNTED reason=Fs(" not in output:
            return "a blank disk must be left alone and said so"
    elif (storage, int(count)) != ("disk", files) or "WOLFOS_DISK_NOT_MOUNTED" in output:
        return f"mounted {storage} with {count} files, want the disk with {files}"
    layouts = re.findall(r"(?m)^WOLFOS_DESKTOP_READY .* layout=(\S+) ", output)
    if layouts != ["tr-q" if files is None else "us"]:
        return f"keyboard layouts at the start: {layouts}"
    return None


def check_halted(kind: str, output: str, refused: int) -> str | None:
    """The desktop's account of its disk, and the VT-d proof after it."""
    counts = COUNTS.findall(output)
    if len(counts) != 1:
        return f"{len(counts)} disk summaries, want one"
    reads, writes, through, flushes, said, cancelled = map(int, counts[0])
    # A write through the disk's cache (FUA) is on it for good without a flush.
    if not reads or not writes or not through + flushes or through > writes or said != refused:
        return f"disk summary {counts[0]}, want {refused} refused"
    problem = vtd.check_evidence(KINDS[kind], output)
    if problem:
        return problem
    # The desktop's commands, the reference read and three probe reads are
    # all the driver sent, but for AHCI's IDENTIFY DEVICE, one at the start
    # and one after each reset of the controller.
    line = KINDS[kind].line.search(output)
    commands = int(line[2] if kind == "nvme" else line[3]) - (kind == "ahci") * (1 + output.count("WOLFOS_DISK_RESTARTED"))
    asked = reads + writes + flushes + refused + cancelled
    if commands != asked + 4:
        return f"{commands} commands for {asked} asked for and 4 of the proof"
    return None


class Desktop:
    """The booted desktop, typed at like a person would."""

    def __init__(self, kind: str, iso: Path, root: Path, drive: str):
        control = root / "qmp.sock"
        control.unlink(missing_ok=True)
        device = (["-device", f"nvme,serial={SERIAL},drive=disk"] if kind == "nvme"
                  else ["-device", f"ide-hd,drive=disk,bus=ide.0,serial={SERIAL}"])
        self.output = bytearray()
        self.deadline = time.monotonic() + 150
        self.proc = subprocess.Popen(
            ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std", "-nic", "none",
             "-cpu", "qemu64,+rdrand,+rdseed,enforce", "-cdrom", str(iso.resolve()), "-boot", "d",
             "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot", "-action", "panic=shutdown",
             "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
             "-drive", f"{drive},if=none,id=disk", *device, "-qmp", f"unix:{control},server=on,wait=off"],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
        try:
            self.qmp = Qmp(control, self.deadline)
            self.wait("WOLFOS_DESKTOP_READY ")
            self.wait("focus=terminal\r\n")
        except Exception:
            print(self.text()[-8000:], file=sys.stderr)
            self.stop()
            raise

    def text(self) -> str:
        return self.output.decode(errors="replace")

    def stop(self):
        """The power goes, whatever the guest is doing."""
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait(timeout=10)

    def wait(self, marker: str, start: int = 0):
        wait_for(self.proc, self.output, marker.encode(), self.deadline, start=start)

    def enter(self, line: str, marker: str):
        start = len(self.output)
        self.qmp.keys(*(KEYS.get(letter, letter) for letter in line), "ret")
        self.wait(marker, start)

    def save(self, name: str, word: str):
        self.enter(f"echo {word} > {name}", "WOLFOS_DESKTOP_FILES_CHANGED ")

    def check(self):
        self.enter("disk check", CHECK + "\r\n")

    def halt(self):
        self.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
        self.wait("_IOMMU_ISOLATION ")
        self.wait("after_permits=0\r\n")


def require(problem: str | None):
    if problem:
        raise ValueError(problem)


def proof(kind: str, iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-desktop-disk-") as tmp:
        root = Path(tmp)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        plain = f"file={disk},format=raw"

        def boot(name, drive, body):
            desktop = Desktop(kind, iso, root, drive)
            try:
                body(desktop)
                output = desktop.text()
                print(f"--- {kind}: {name} ---\n{output}", flush=True)
                return output
            except Exception:
                print(desktop.text()[-8000:], file=sys.stderr)
                raise
            finally:
                desktop.stop()

        def first(desktop):
            if any(disk.read_bytes()):
                raise ValueError("the blank disk was written before anyone asked")
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            desktop.enter("disk format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
            # Kept on the new volume; the later boots start with it.
            desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.enter("install hello", "WOLFOS_DESKTOP_COMMAND name=install\r\n")
            desktop.save("first.txt", "wolfdiskfirst")
            desktop.check()
            desktop.halt()

        output = boot("first boot", plain, first)
        require(check_mount(kind, output, None))
        require(check_halted(kind, output, 0))
        image = disk.read_bytes()
        if b"wolfdiskfirst\n" not in image or b"\x7fELF" not in image:
            raise ValueError("the files of the first boot are not on the image")
        print(f"PASS: {kind}: a blank disk left alone, formatted on request and written through VT-d", flush=True)

        def second(desktop):
            desktop.enter("run apps/hello.elf", "WOLFOS_APP_EXIT name=hello ")
            desktop.save("second.txt", "wolfdisksecond")
            # On a disk that takes long a save may still wait (ADR-0471).
            desktop.enter("disk sync", "WOLFOS_DESKTOP_COMMAND name=disk_sync\r\n")

        output = boot("second boot", plain, second)
        require(check_mount(kind, output, 3))
        if not re.search(r"(?m)^WOLFOS_APP_EXIT name=hello pid=1 exit=0 .*pmm_no_leak=1\r?$", output):
            raise ValueError("the program on the disk did not run to exit 0")
        print(f"PASS: {kind}: mounted again, its program ran, and the power went after a write", flush=True)

        rule = root / "fault.conf"
        rule.write_text('[inject-error]\nevent = "none"\niotype = "write"\nerrno = "5"\nonce = "on"\n')
        faulty = f"driver=raw,file.driver=blkdebug,file.config={rule},file.image.driver=file,file.image.filename={disk}"

        def third(desktop):
            desktop.check()
            desktop.enter("echo wolfdisklost > lost.txt", "WOLFOS_DESKTOP_COMMAND name=")
            desktop.save("third.txt", "wolfdiskthird")
            desktop.check()
            desktop.halt()

        output = boot("third boot", faulty, third)
        require(check_mount(kind, output, 4))
        # The write was refused beside others. NVMe says which it was, and that
        # save fails. AHCI does not, so all are done once more, one by one, and
        # nothing fails (ADR-0480).
        told = output.count("WOLFOS_AHCI_COMMAND_REFUSED")
        if told != (kind == "ahci"):
            raise ValueError(f"the refusal was seen {told} times")
        require(check_halted(kind, output, int(kind == "nvme")))
        print(f"PASS: {kind}: whole after the power cut; one refused write "
              + ("failed alone" if kind == "nvme" else "was made good"), flush=True)

        def fourth(desktop):
            desktop.check()
            desktop.save("fourth.txt", "wolfdiskfourth")
            desktop.halt()

        output = boot("fourth boot", plain, fourth)
        require(check_mount(kind, output, 5 + (kind == "ahci")))
        require(check_halted(kind, output, 0))
        image = disk.read_bytes()
        for word in (b"wolfdiskfirst\n", b"wolfdisksecond\n", b"wolfdiskthird\n", b"wolfdiskfourth\n"):
            if word not in image:
                raise ValueError(f"{word!r} is not on the image")
        print(f"PASS: {kind}: every file there at the last boot; stray DMA denied and the controller shut down", flush=True)


def main() -> int:
    if len(sys.argv) != 3 or sys.argv[1] not in KINDS or not Path(sys.argv[2]).is_file():
        print("Usage: desktop_disk_iommu_smoke.py nvme|ahci ISO")
        return 2
    try:
        proof(sys.argv[1], Path(sys.argv[2]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
