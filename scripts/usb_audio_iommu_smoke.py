#!/usr/bin/env python3
"""The USB audio proof with every xHCI access translated (ADR-0427).

`usb_audio_smoke` runs unchanged, with the same two devices and the same
sample-exact checks, on QEMU's Intel VT-d and AMD-Vi units. The controller
reaches 42 frames only through a domain that gives each the least access its
role needs. Afterwards a read of the audio device's configuration is aimed
at a physical address outside the domain and at a page just revoked: the
unit must refuse both, and the controller must go on working.
"""
from pathlib import Path
import re
import sys

import amdvi_driver_proof as amdvi
from usb_audio_smoke import run, side_by_side

FRAMES, REVOKED = 42, 41
IOVA, PAGE = amdvi.IOVA_BASE, amdvi.PAGE
DRIVER = re.compile(
    r"(?m)^WOLFOS_USB_AUDIO_IOMMU_DRIVER_OK controller_was_enabled=[01] mapped=(\d+) read_only=(\d+) "
    r"write_only=(\d+) read_write=(\d+) faults_during_io=0\r?$"
)
BDF = r"(00:[0-9a-f]{2}\.[0-7])"
BEGIN = re.compile(
    rf"(?m)^WOLFOS_USB_AUDIO_IOMMU_BEGIN bdf={BDF} unit=0x[0-9a-f]+ version=0x[0-9a-f]+ cap=0x[0-9a-f]+ "
    r"ecap=0x[0-9a-f]+ mgaw=([0-9]+) scope=(?:device|include_all) domain=1 iova_base=(0x[0-9a-f]+) "
    r"other_bus_masters_stopped=[0-9]+ fault_records=([0-9]+)\r?$"
)
OK = re.compile(
    rf"(?m)^WOLFOS_USB_AUDIO_IOMMU_OK bdf={BDF} sid=(0x[0-9a-f]{{4}}) canary=(0x[0-9a-f]+) bypass_fault=1 "
    r"bypass_reason=5 bypass_status=0x[0-9a-f]+ bypass_overflow=[01] canary_intact=1 read_after_fault=1 "
    r"revoked_iova=(0x[0-9a-f]+) revoke_fault=1 revoke_status=0x[0-9a-f]+ revoke_overflow=[01] "
    rf"revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked={FRAMES} te=0 bus_master_left=0 "
    r"frames_returned=1 tables_returned=1 unmapped=1\r?$"
)
ISOLATION = re.compile(
    rf"(?m)^WOLFOS_USB_AUDIO_IOMMU_ISOLATION bdf={BDF} before=000000 live=110111 live_permits=0 "
    r"live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none "
    rf"remapping_through_io=1 iotlb_queued={FRAMES} iotlb_register={FRAMES} iec_queued=1 remapping_off=1 "
    r"iqa_latched=[01] after=[01]00000 after_permits=0\r?$"
)
SOUND = re.compile(r"(?m)^WOLFOS_USB_AUDIO_OK ")
FORBIDDEN = ("WOLFOS_USB_AUDIO_IOMMU_ERROR", "WOLFOS_USB_AUDIO_IOMMU_FAULT_MISMATCH",
             "WOLFOS_USB_AUDIO_IOMMU_FRAMES_KEPT")
MACHINES = {
    "vtd": ("-smp", "2", "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on"),
    # The EDU revocation proof runs on the AMD-Vi unit first (ADR-0399).
    "amdvi": ("-smp", "1", "-device", "amd-iommu,intremap=on", "-device", "edu"),
}


def check_driver(line):
    want = (FRAMES, 26, 8, 8)
    return None if tuple(map(int, line.groups())) == want else f"mapped frames {line.groups()}, want {want}"


def check_vtd(output):
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    found = []
    for name, pattern in (("BEGIN", BEGIN), ("sound", SOUND), ("DRIVER_OK", DRIVER), ("OK", OK), ("ISOLATION", ISOLATION)):
        match, problem = amdvi.one(pattern, output, name)
        if problem:
            return problem
        found.append(match)
    begin, _, driver, ok, isolation = found
    if [m.start() for m in found] != sorted(m.start() for m in found):
        return "VT-d evidence out of order"
    if not begin[1] == ok[1] == isolation[1]:
        return "different PCI functions"
    device, function = begin[1][3:].split(".")
    if int(ok[2], 16) != int(device, 16) * 8 + int(function):
        return "wrong fault requester"
    if int(begin[2]) < 48 or int(begin[3], 16) != IOVA or int(begin[4]) < 1:
        return "wrong translation geometry"
    canary = int(ok[3], 16)
    if not 0 < canary < amdvi.RAM_BYTES or canary % PAGE:
        return "invalid canary"
    if int(ok[4], 16) != IOVA + REVOKED * PAGE:
        return "wrong revoked address"
    return check_driver(driver)


def check_amdvi(output):
    return amdvi.check_evidence(amdvi.Driver("USB_AUDIO", "xhci", FRAMES, REVOKED, DRIVER, check_driver), output)


CHECKS = {"vtd": check_vtd, "amdvi": check_amdvi}


def main() -> int:
    isos = dict(zip(("vtd", "amdvi"), map(Path, sys.argv[1:])))
    if len(sys.argv) != 3 or not all(iso.is_file() for iso in isos.values()):
        print("Usage: usb_audio_iommu_smoke.py VTD_ISO AMDVI_ISO")
        return 2
    # Two machines at a time: the sound is made in real time.
    return max(side_by_side([
        (f"{backend}: USB Audio Class {version}",
         lambda backend=backend, version=version: run(isos[backend], version, MACHINES[backend], CHECKS[backend]))
        for version in (1, 2)
    ]) for backend in isos)


if __name__ == "__main__":
    sys.exit(main())
