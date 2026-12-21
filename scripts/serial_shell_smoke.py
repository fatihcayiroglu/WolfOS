#!/usr/bin/env python3
"""Exercise the opt-in WolfOS COM1 console through genuine QEMU serial input."""
from __future__ import annotations

import pathlib
import re
import select
import subprocess
import sys
import time

from pmm_audit_evidence import validate_pmm_audit

TIMEOUT = 40.0


def await_marker(proc: subprocess.Popen[bytes], output: bytearray, marker: bytes,
                 *, start: int = 0) -> None:
    deadline = time.monotonic() + TIMEOUT
    while marker not in output[start:]:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"missing {marker.decode()}: {output[-3000:]!r}")
        ready, _, _ = select.select([proc.stdout], [], [], min(remaining, 0.5))
        if ready:
            chunk = proc.stdout.read(4096)
            if not chunk:
                raise RuntimeError(f"QEMU closed serial before {marker!r}: {output[-3000:]!r}")
            output.extend(chunk)
        elif proc.poll() is not None:
            raise RuntimeError(f"QEMU exited {proc.returncode} before {marker!r}")


# Require a new command-scoped status record, and independently compare
# the immutable fields to the boot transcript and allocator conservation.
NUMBER = rb"([0-9]{1,20})"
STATUS = re.compile(
    rb"WOLFOS_SHELL_STATUS cpus=" + NUMBER + rb" width=" + NUMBER
    + rb" height=" + NUMBER + rb" devices=" + NUMBER + rb" displays=" + NUMBER
    + rb" networks=" + NUMBER + rb" storage=" + NUMBER + rb" total_frames=" + NUMBER
    + rb" metadata_frames=" + NUMBER + rb" allocated_frames=" + NUMBER
    + rb" free_frames=" + NUMBER + rb" mode=diagnostic"
)
BOOT_CPU = re.compile(rb"WOLFOS_SMP_APS_OK total=" + NUMBER
                      + rb" bsp_lapic=" + NUMBER + rb" ap_acks=" + NUMBER)
BOOT_FB = re.compile(rb"WOLFOS_FRAMEBUFFER_OK " + NUMBER + rb"x" + NUMBER)
BOOT_PCI = re.compile(rb"WOLFOS_PCI_OK devices=" + NUMBER + rb" displays=" + NUMBER
                      + rb" networks=" + NUMBER + rb" storage=" + NUMBER)
BOOT_PMM = re.compile(rb"WOLFOS_PMM_OK regions=" + NUMBER + rb" total_frames=" + NUMBER
                      + rb" free_frames=" + NUMBER + rb" metadata_frames=" + NUMBER
                      + rb" bitmap_bytes=" + NUMBER)


def unique_record(output: bytes, prefix: bytes, pattern: re.Pattern[bytes]):
    records = [line for line in output.splitlines() if line.startswith(prefix)]
    if len(records) != 1:
        return None
    match = pattern.fullmatch(records[0])
    return tuple(map(int, match.groups())) if match is not None else None


def validate_status(boot: bytes, response: bytes) -> bool:
    if b"WOLFOS_SHELL_STATUS_FAIL" in response:
        return False
    cpu = unique_record(boot, b"WOLFOS_SMP_APS_OK ", BOOT_CPU)
    fb = unique_record(boot, b"WOLFOS_FRAMEBUFFER_OK ", BOOT_FB)
    pci = unique_record(boot, b"WOLFOS_PCI_OK ", BOOT_PCI)
    pmm = unique_record(boot, b"WOLFOS_PMM_OK ", BOOT_PMM)
    status = unique_record(response, b"WOLFOS_SHELL_STATUS ", STATUS)
    if any(record is None for record in (cpu, fb, pci, pmm, status)):
        return False
    cpus, width, height, devices, displays, networks, storage, total, meta, allocated, free = status
    return (cpus > 0 and cpu[0] == cpus and cpu[2] == cpus - 1
            and width > 0 and height > 0 and fb == (width, height)
            and devices > 0 and displays > 0 and pci == (devices, displays, networks, storage)
            and max(displays, networks, storage) <= devices
            and total > 0 and total == pmm[1] and meta == pmm[3]
            and pmm[2] + pmm[3] <= total and meta + allocated + free == total
            and all(n <= (1 << 64) - 1 for n in status))


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: serial_shell_smoke.py path/to/wolfos-serial-shell.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"missing ISO: {iso}")
        return 2

    command = [
        "qemu-system-x86_64", "-M", "q35", "-m", "512M",
        "-cdrom", str(iso), "-boot", "d",
        "-serial", "stdio", "-monitor", "none", "-display", "none",
        "-no-reboot",
    ]
    try:
        proc = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, bufsize=0,
        )
    except FileNotFoundError:
        print("missing qemu-system-x86_64")
        return 2
    output = bytearray()
    try:
        await_marker(proc, output, b"WOLFOS_BOOT_OK")
        await_marker(proc, output, b"WOLFOS_SHELL_READY")
        pmm_problem = validate_pmm_audit(output.decode("ascii", errors="replace"))
        if pmm_problem is not None:
            raise RuntimeError(f"boot allocator bitmap audit: {pmm_problem}")
        await_marker(proc, output, b"WOLFOS_FB_TEXT_OK glyph_pixels=")
        await_marker(proc, output, b"WOLFOS_FB_CONSOLE_OK cols=")
        await_marker(proc, output, b"WOLFOS_BOOT_SELFTESTS_SKIPPED mode=non_smoke")
        forbidden = (
            b"WOLFOS_PMM_TEST_OK",
            b"WOLFOS_PAGING_MAP_OK",
            b"WOLFOS_CONTEXT_OK",
            b"WOLFOS_KTHREAD_OK",
            b"WOLFOS_CTX_BATCH_OK",
        )
        for marker in forbidden:
            if marker in output:
                raise RuntimeError(f"interactive boot unexpectedly ran stress check: {marker!r}")
        # Deliver a real CRLF, followed by two more commands in the same
        # serial stream. By the ABOUT output, all prior prompts are emitted.
        # One extra prompt would prove that LF was treated as another Enter.
        proc.stdin.write(b"help\r\nmem\rabout\r")
        proc.stdin.flush()
        await_marker(proc, output, b"WOLFOS_SHELL_ABOUT")
        before_about = output.split(b"WOLFOS_SHELL_ABOUT", 1)[0]
        for marker in (b"WOLFOS_SHELL_HELP", b"WOLFOS_SHELL_MEM"):
            if marker not in before_about:
                raise RuntimeError(f"missing earlier command output: {marker!r}")
        prompts = before_about.count(b"wolfos> ")
        if prompts != 3:
            raise RuntimeError(f"CRLF caused duplicate/missing prompts: {prompts} (expected 3)")
        print("PASS: CRLF produced one command and one prompt")
        # CPUID already appears during boot. Require a NEW, command-scoped
        # identity record rather than accepting that earlier boot marker.
        proc.stdin.write(b"cpu\r")
        proc.stdin.flush()
        await_marker(proc, output, b"WOLFOS_SHELL_CPU_END")
        scoped = output.split(b"WOLFOS_SHELL_CPU_BEGIN", 1)
        if len(scoped) != 2:
            raise RuntimeError("CPU command never began")
        cpu_record = scoped[1].split(b"WOLFOS_SHELL_CPU_END", 1)[0]
        if b"WOLFOS_CPU_OK vendor=" not in cpu_record:
            raise RuntimeError(f"CPU command did not report CPUID: {cpu_record!r}")
        print("PASS: real COM1 cpu command reports live read-only CPUID")
        # Boot-only PCI enumeration is an immutable snapshot: the shell
        # must show that same snapshot, without a late CF8/CFC rescan.
        boot = re.search(
            rb"WOLFOS_PCI_OK devices=(\d+) displays=(\d+) networks=(\d+) storage=(\d+)",
            output,
        )
        if not boot:
            raise RuntimeError("missing boot-time PCI discovery snapshot")
        proc.stdin.write(b"pci\r")
        proc.stdin.flush()
        await_marker(proc, output, b"WOLFOS_SHELL_PCI_END")
        begin = output.split(b"WOLFOS_SHELL_PCI_BEGIN", 1)
        if len(begin) != 2:
            raise RuntimeError("PCI command never began")
        scoped_pci = begin[1].split(b"WOLFOS_SHELL_PCI_END", 1)[0]
        reported = re.search(
            rb"WOLFOS_SHELL_PCI devices=(\d+) displays=(\d+) networks=(\d+) storage=(\d+)",
            scoped_pci,
        )
        if not reported or reported.groups() != boot.groups():
            raise RuntimeError(f"PCI shell result differs from boot: {scoped_pci!r}")
        if int(reported.group(1)) < 1 or int(reported.group(2)) < 1:
            raise RuntimeError("QEMU PCI discovery did not detect a display device")
        print("PASS: real COM1 pci command matches immutable boot-time device counts")

        # A genuine command must report validated boot facts and the current
        # allocator snapshot. A boot-only marker cannot pass this check.
        boot_output = bytes(output)
        start = len(output)
        proc.stdin.write(b"status\r")
        proc.stdin.flush()
        await_marker(proc, output, b"mode=diagnostic\r\n", start=start)
        if not validate_status(boot_output, bytes(output[start:])):
            raise RuntimeError("status record differs from boot or violates PMM accounting")
        print("PASS: real COM1 status matches CPU, display and device inventory and conserves PMM frames")

        # A control byte inserted into a halt command must not be discarded
        # into an executable command. The next status command must still run.
        start = len(output)
        proc.stdin.write(b"ha\x00lt\r")
        proc.stdin.flush()
        await_marker(proc, output, b"WOLFOS_SHELL_UNKNOWN", start=start)
        if b"WOLFOS_SHELL_HALT" in output[start:]:
            raise RuntimeError("malformed command reached halt")
        start = len(output)
        proc.stdin.write(b"status\r")
        proc.stdin.flush()
        await_marker(proc, output, b"mode=diagnostic\r\n", start=start)
        if not validate_status(boot_output, bytes(output[start:])):
            raise RuntimeError("status did not recover after malformed command")
        print("PASS: corrupted COM1 command rejected; next clean line executes")
        for typed, marker in [
            (b"clear\r", b"WOLFOS_SHELL_CLEAR"),
            (b"somethingelse\r", b"WOLFOS_SHELL_UNKNOWN"),
            (b"halt\r", b"WOLFOS_SHELL_HALT"),
        ]:
            if proc.poll() is not None:
                raise RuntimeError(f"QEMU exited unexpectedly: {proc.returncode}")
            start = len(output)
            proc.stdin.write(typed)
            proc.stdin.flush()
            await_marker(proc, output, marker, start=start)
            print(f"PASS: {marker.decode()}")
        print("PASS: real COM1 input and bounded shell command roundtrips")
        return 0
    except (TimeoutError, RuntimeError, BrokenPipeError) as exc:
        print(f"FAIL: {exc}")
        return 1
    finally:
        if proc.poll() is None:
            proc.terminate()
        try:
            _, err = proc.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            _, err = proc.communicate(timeout=5)
        if err and b"error" in err.lower():
            print(f"QEMU stderr: {err[-1000:].decode(errors='replace')}")
        if b"WOLFOS_SHELL_HALT" not in output:
            print(output[-3000:].decode(errors="replace"))


if __name__ == "__main__":
    sys.exit(main())
