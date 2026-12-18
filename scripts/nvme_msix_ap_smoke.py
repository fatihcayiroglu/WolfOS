#!/usr/bin/env python3
"""Require WolfOS's NVMe driver core to complete I/O through MSI-X on an AP.

The validator attaches the same 1 MiB patterned image as nvme_driver_smoke.py
to QEMU's NVMe controller and boots the nvme-msix-ap-smoke kernel with 3 and
then 4 vCPUs. The BSP submits with interrupts off; MSI-X entry 0 (admin
completions) is aimed at the first AP and entry 1 (I/O queue 1) at a second
AP, whose interrupt handler reaps every I/O completion. Midway the I/O entry
is masked, a read's completion must stay pending, and the entry is re-aimed
at another CPU and unmasked: the pending message must reach only that CPU.

The evidence line must show every admin command acknowledged by one message
on the admin AP, every I/O completion reaped on the CPU the entry pointed
at, the ring wrapped by the handler, an out-of-range read refused, and
everything restored. After each run the host checks the image itself.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from nvme_driver_smoke import IMAGE_BYTES, PAGE, SERIAL, check_image, make_image

CPU_COUNTS = (3, 4)
BATCH = 4
ADMIN_COMMANDS = 6
# 6 reads, write, flush, read back, and the batch of 4.
IO_BEFORE_MOVE = 6 + 3 + BATCH
# The masked read, 4 reads, 35 ring reads and the out-of-range read.
IO_AFTER_MOVE = 1 + 4 + 35 + 1
RING_ENTRIES = 16
BLOCK_BYTES = 512

FORBIDDEN = (
    "WOLFOS_NVME_MSIX_ERROR",
    "WOLFOS_NVME_MSIX_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_NVME_MSIX_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) cap=(0x[0-9a-f]+) "
    r"table_size=([0-9]+) table_bir=([0-9]) pba_bir=([0-9]) admin_cpu=([0-9]+) "
    r"io_cpu=([0-9]+) moved_cpu=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_NVME_MSIX_OK bdf=00:([0-9a-f]{2})\.([0-7]) cap=(0x[0-9a-f]+) "
    r"cpus=([0-9]+) aps=([0-9]+) controller_was_enabled=([01]) admin_cpu=([0-9]+) "
    r"io_cpu=([0-9]+) moved_cpu=([0-9]+) admin_commands=([0-9]+) admin_messages=([0-9]+) "
    r"io_completions=([0-9]+) io_before_move=([0-9]+) io_after_move=([0-9]+) "
    r"io_messages=([0-9]+) empty_messages=([0-9]+) batch=([0-9]+) pending_seen=1 migrated=1 "
    r"stale_after_migrate=0 io_wraps=([0-9]+) tail_lba=([0-9]+) write_lba=([0-9]+) "
    r"out_of_range=1 eoi=([0-9]+) wrong_cpu=0 unknown_cpu=0 stray=0 contended=0 foreign=0 "
    r"spurious=0 unexpected_ipi=0 ap_lapic_idle=1 bsp_if=0 restored=1 bus_master_left=0 "
    r"frames_returned=1 unmapped=1\r?$"
)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


PHASE = re.compile(r"(?m)^WOLFOS_NVME_MSIX_PHASE name=([a-z_]+)\r?$")


def last_phase(output: str) -> str | None:
    """The last phase the proof announced, to name where a timed-out run stopped."""
    phases = PHASE.findall(output)
    return phases[-1] if phases else None


SLOW_WAIT = re.compile(r"(?m)^WOLFOS_NVME_MSIX_SLOW_WAIT (.*?)\r?$")


def last_slow_wait(output: str) -> str | None:
    """What a teardown wait had counted when it ran long, if it said so."""
    waits = SLOW_WAIT.findall(output)
    return waits[-1] if waits else None


def check_evidence(output: str, cpus: int) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    begin, problem = one(BEGIN, output, "BEGIN")
    if problem:
        return problem
    ok, problem = one(OK, output, "OK")
    if problem:
        return problem
    if begin.group(1, 2, 3) != ok.group(1, 2, 3):
        return "BEGIN and OK name different functions or capabilities"
    if int(begin.group(4)) < 2:
        return "the MSI-X table has fewer than two entries"
    if (begin.group(5), begin.group(6)) != ("0", "0"):
        return "QEMU's NVMe controller keeps its MSI-X table and PBA in BAR0"
    admin_cpu, io_cpu, moved_cpu = (int(begin.group(i)) for i in (7, 8, 9))
    if (admin_cpu, io_cpu, moved_cpu) != tuple(int(ok.group(i)) for i in (7, 8, 9)):
        return "BEGIN and OK disagree on where the entries were aimed"
    if int(ok.group(4)) != cpus or int(ok.group(5)) != cpus - 1:
        return f"cpus={ok.group(4)} aps={ok.group(5)}, want {cpus} and {cpus - 1}"
    if admin_cpu == io_cpu or moved_cpu == io_cpu:
        return "the I/O entry must start and end on a CPU other than its first one"
    if cpus >= 4 and moved_cpu == admin_cpu:
        return "with three APs the I/O entry must move to an AP of its own"
    if cpus == 3 and moved_cpu != admin_cpu:
        return "with two APs the I/O entry moves to the admin AP"
    admin_commands, admin_messages = int(ok.group(10)), int(ok.group(11))
    if admin_commands != ADMIN_COMMANDS or admin_messages != admin_commands:
        return f"{admin_messages} admin messages for {admin_commands} admin commands, want 6 each"
    completions, before, after = (int(ok.group(i)) for i in (12, 13, 14))
    if (before, after) != (IO_BEFORE_MOVE, IO_AFTER_MOVE) or completions != before + after:
        return f"I/O completions {before}+{after}={completions}, want {IO_BEFORE_MOVE}+{IO_AFTER_MOVE}"
    messages, empty = int(ok.group(15)), int(ok.group(16))
    working = messages - empty
    # Every command but the batch was alone in flight, so QEMU sent it a
    # message of its own; the batch's completions may share messages. A
    # handler still draining can take the next lone command's completion
    # before that command's own message arrives; the message then finds
    # nothing and counts as empty (CI run 48945373707: 51 messages, one
    # empty, for 54 completions). So the messages, empty ones included,
    # cover every completion outside the batch, and no working message
    # reaps less than one completion.
    if messages < completions - (BATCH - 1):
        return f"{messages} I/O messages for {completions} completions"
    if not 1 <= working <= completions:
        return f"{working} I/O messages reaped {completions} completions"
    if empty > messages:
        return "more empty I/O messages than messages"
    if int(ok.group(17)) != BATCH:
        return f"batch {ok.group(17)}, want {BATCH}"
    if int(ok.group(18)) != completions // RING_ENTRIES:
        return f"io_wraps={ok.group(18)}, want {completions // RING_ENTRIES}"
    per_page = PAGE // BLOCK_BYTES
    if int(ok.group(19)) != IMAGE_BYTES // BLOCK_BYTES - per_page or int(ok.group(20)) != per_page:
        return "tail or write LBA does not match the 1 MiB namespace"
    if int(ok.group(21)) != admin_messages + messages:
        return f"eoi={ok.group(21)}, want one per message ({admin_messages + messages})"
    boot = output.find("WOLFOS_BOOT_OK")
    if not (begin.start() < ok.start() < boot):
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-nvme-msix-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "nvme.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", str(cpus),
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={disk},if=none,id=nvm,format=raw",
            "-device", f"nvme,serial={SERIAL},drive=nvm",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        except subprocess.TimeoutExpired:
            output = serial.read_text(errors="replace") if serial.exists() else ""
            print(
                f"FAIL: NVMe MSI-X smoke timed out with {cpus} vCPUs; "
                f"last phase: {last_phase(output) or 'none'}; "
                f"slow wait: {last_slow_wait(output) or 'none'}"
            )
            print(output)
            return False
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output, cpus)
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            write_lba = int(OK.search(output).group(20))
            problem = check_image(before, disk.read_bytes(), write_lba, BLOCK_BYTES)
        if problem is not None:
            print(f"FAIL ({cpus} vCPUs): {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            f"PASS ({cpus} vCPUs): admin completions signalled on one AP, every I/O completion "
            "reaped by the MSI-X handler on the CPU its entry pointed at, a completion held "
            "pending while masked reached only the new CPU, the ring wrapped in the handler, "
            "and the host found the written page in the image"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: nvme_msix_ap_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all(run_once(iso, cpus) for cpus in CPU_COUNTS) else 1


if __name__ == "__main__":
    sys.exit(main())
