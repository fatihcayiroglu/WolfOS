#!/usr/bin/env python3
"""Drive WolfOS's AHCI driver through injected disk faults (ADR-0397).

The validator attaches the AHCI driver proof's patterned 1 MiB SATA image
through QEMU's blkdebug layer, whose rule fails every read of sector 1024
with an I/O error, and boots the ahci-fault-smoke kernel. The kernel must:

- see the read of sector 1024 refused by the device with an error status
  and no data moved, recover the port, and read the first sector again;
- when it says so, issue a read the validator holds back in blkdebug,
  give up on it without an error, stop the command engine and wait; the
  validator then lets the read go (blkdebug must still hold it, which
  proves the driver timed out on a live command);
- reset the HBA, bring the port up, identify the disk and read it again.

The image must be unchanged afterwards: nothing here writes.
"""
from pathlib import Path
import re
import subprocess
import sys

import storage_fault
from ahci_driver_smoke import SERIAL, STS_ERR, make_image

MEDIA_LBA = 1024
# identify, the refused read, the read after it, the held read, identify
# again after the reset, then four reads.
COMMANDS = 1 + 1 + 1 + 1 + 1 + 4
HOLD = "WOLFOS_AHCI_FAULT stage=hold"
TIMED_OUT = "WOLFOS_AHCI_FAULT stage=timed_out"
FORBIDDEN = (
    "WOLFOS_AHCI_ERROR",
    "WOLFOS_AHCI_FAULT_TEST_FAILED",
    "WOLFOS_AHCI_COMMAND_REFUSED",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
OK = re.compile(
    r"(?m)^WOLFOS_AHCI_FAULT_OK media_lba=([0-9]+) media_status=(0x[0-9a-f]{2}) "
    r"media_error=(0x[0-9a-f]{2}) media_moved=0 recovered=1 timeout_is=(0x[0-9a-f]{8}) "
    r"timeout_tfd=(0x[0-9a-f]{4}) engine_stopped=([01]) late_dma=([01]) reset=1 identify_again=1 "
    r"reads_after=4 commands=([0-9]+) bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)
IDENTIFY = re.compile(r'(?m)^WOLFOS_AHCI_IDENTIFY serial="([^"]*)" model="QEMU HARDDISK"')


def check_output(output: str, held: bool) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = output.splitlines()
    stages = [line.rstrip("\r") for line in lines if line.startswith("WOLFOS_AHCI_FAULT stage=")]
    if stages != [HOLD, TIMED_OUT]:
        return f"the driver stopped for {stages}, want the hold and the time-out"
    if not held:
        return "blkdebug held no read when the driver gave up, so it did not time out on a live command"
    found = list(OK.finditer(output))
    if len(found) != 1:
        return f"want exactly one WOLFOS_AHCI_FAULT_OK line, found {len(found)}"
    ok = found[0]
    identify = IDENTIFY.search(output)
    if identify is None or identify.group(1) != SERIAL:
        return "the disk was not identified as the image the host attached"
    if int(ok.group(1)) != MEDIA_LBA:
        return f"the failed read was at {ok.group(1)}, want {MEDIA_LBA}"
    if not int(ok.group(2), 16) & STS_ERR or int(ok.group(3), 16) == 0:
        return "the media error did not come back as a device error"
    if int(ok.group(4), 16) & ((1 << 30) | (1 << 29) | (1 << 28) | (1 << 27) | (1 << 26) | (1 << 24) | (1 << 23)):
        return f"the held read reported an error ({ok.group(4)}), not a time-out"
    if ok.group(6) != "1":
        return "the command engine did not stop when the driver gave up"
    if int(ok.group(8)) != COMMANDS:
        return f"{ok.group(8)} commands, want {COMMANDS}"
    order = [output.find(HOLD), output.find(TIMED_OUT), ok.start(), output.find("WOLFOS_BOOT_OK")]
    if -1 in order or order != sorted(order):
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ahci_fault_smoke.py ISO")
        return 2
    before = make_image()
    try:
        code, text, held, after = storage_fault.run(
            Path(sys.argv[1]), before, MEDIA_LBA,
            ["-device", f"ide-hd,drive=disk,bus=ide.0,serial={SERIAL},id=sata"], "sata", "WOLFOS_AHCI_FAULT")
    except (OSError, ValueError, TimeoutError, ConnectionError, subprocess.TimeoutExpired) as error:
        print(f"FAIL: AHCI fault run: {error}")
        return 1
    print(text)
    problem = None if code == 33 else f"QEMU exit {code}, expected 33"
    problem = problem or check_output(text, held)
    if problem is None and after != before:
        problem = "the image changed, but nothing here writes"
    if problem:
        print(f"FAIL: {problem}")
        return 1
    print("PASS: the AHCI driver saw a media error refused with no data moved and recovered the port; "
          "it gave up on a read blkdebug held back, stopped the command engine, reset the HBA after "
          "the read was let go, identified the disk and read it again")
    return 0


if __name__ == "__main__":
    sys.exit(main())
