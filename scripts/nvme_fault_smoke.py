#!/usr/bin/env python3
"""Drive WolfOS's NVMe driver through injected namespace faults (ADR-0397).

The validator attaches the NVMe driver proof's patterned 1 MiB image
through QEMU's blkdebug layer, whose rule fails every read of block 1024
with an I/O error, and boots the nvme-fault-smoke kernel. The kernel must:

- see its read of the page at block 1024 completed with an error status
  and nothing in the buffer, then read the first page again;
- when it says so, issue a read the validator holds back in blkdebug and
  give up on it; the validator then lets the read go (blkdebug must still
  hold it, which proves the driver timed out on a live command);
- reset the controller, clear its queues, enable it again, make its I/O
  queues again, read the first page four times and shut down normally.

The image must be unchanged afterwards: nothing here writes.
"""
from pathlib import Path
import re
import subprocess
import sys

import storage_fault
from nvme_driver_smoke import IMAGE_BYTES, SERIAL, make_image

MEDIA_LBA = 1024
BLOCK_BYTES = 512
HOLD = "WOLFOS_NVME_FAULT stage=hold"
TIMED_OUT = "WOLFOS_NVME_FAULT stage=timed_out"
# The refused read, the read after it, the held read, then four reads
# after the reset.
IO_COMMANDS = 3 + 4
# NVMe status code type 2, Media and Data Integrity Errors.
SCT_MEDIA = 2
FORBIDDEN = (
    "WOLFOS_NVME_ERROR",
    "WOLFOS_NVME_FAULT_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
OK = re.compile(
    r"(?m)^WOLFOS_NVME_FAULT_OK namespace_blocks=([0-9]+) media_lba=([0-9]+) media_status=(0x[0-9a-f]{3}) "
    r"media_dma=0 recovered=1 timed_out=1 late_completion=([01]) late_dma=([01]) reset=1 "
    r"reads_after=4 io_commands=([0-9]+) shutdown=1 bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)


def check_output(output: str, held: bool) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    stages = [line.rstrip("\r") for line in output.splitlines() if line.startswith("WOLFOS_NVME_FAULT stage=")]
    if stages != [HOLD, TIMED_OUT]:
        return f"the driver stopped for {stages}, want the hold and the time-out"
    if not held:
        return "blkdebug held no read when the driver gave up, so it did not time out on a live command"
    found = list(OK.finditer(output))
    if len(found) != 1:
        return f"want exactly one WOLFOS_NVME_FAULT_OK line, found {len(found)}"
    ok = found[0]
    if int(ok.group(1)) != IMAGE_BYTES // BLOCK_BYTES:
        return f"the namespace has {ok.group(1)} blocks, want the 1 MiB image's"
    if int(ok.group(2)) != MEDIA_LBA:
        return f"the failed read was at {ok.group(2)}, want {MEDIA_LBA}"
    status = int(ok.group(3), 16)
    if status == 0 or status >> 8 != SCT_MEDIA:
        return f"the media error came back as status {ok.group(3)}, not a media error"
    if ok.group(4) != "1":
        return "the held read never posted its completion after it was let go"
    if int(ok.group(6)) != IO_COMMANDS:
        return f"{ok.group(6)} I/O commands, want {IO_COMMANDS}"
    order = [output.find(HOLD), output.find(TIMED_OUT), ok.start(), output.find("WOLFOS_BOOT_OK")]
    if -1 in order or order != sorted(order):
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: nvme_fault_smoke.py ISO")
        return 2
    before = make_image()
    try:
        code, text, held, after = storage_fault.run(
            Path(sys.argv[1]), before, MEDIA_LBA,
            ["-device", f"nvme,serial={SERIAL},drive=disk,id=nvm"], "nvm", "WOLFOS_NVME_FAULT")
    except (OSError, ValueError, TimeoutError, ConnectionError, subprocess.TimeoutExpired) as error:
        print(f"FAIL: NVMe fault run: {error}")
        return 1
    print(text)
    problem = None if code == 33 else f"QEMU exit {code}, expected 33"
    problem = problem or check_output(text, held)
    if problem is None and after != before:
        problem = "the image changed, but nothing here writes"
    if problem:
        print(f"FAIL: {problem}")
        return 1
    print("PASS: the NVMe driver saw a media error completed with an error status and nothing in the buffer; "
          "it gave up on a read blkdebug held back, reset the controller after the read was let go, made "
          "its queues again, read the namespace again and shut down normally")
    return 0


if __name__ == "__main__":
    sys.exit(main())
