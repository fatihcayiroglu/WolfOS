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
import vtd_driver_proof as vtd
from usb_audio_smoke import run, side_by_side

FRAMES, REVOKED = 42, 41
DRIVER = re.compile(
    r"(?m)^WOLFOS_USB_AUDIO_IOMMU_DRIVER_OK controller_was_enabled=[01] mapped=(\d+) read_only=(\d+) "
    r"write_only=(\d+) read_write=(\d+) faults_during_io=0\r?$"
)
SOUND = re.compile(r"(?m)^WOLFOS_USB_AUDIO_OK ")
MACHINES = {
    "vtd": ("-smp", "2", "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on"),
    # The EDU revocation proof runs on the AMD-Vi unit first (ADR-0399).
    "amdvi": ("-smp", "1", "-device", "amd-iommu,intremap=on", "-device", "edu"),
}


def check_driver(line):
    want = (FRAMES, 26, 8, 8)
    return None if tuple(map(int, line.groups())) == want else f"mapped frames {line.groups()}, want {want}"


DRIVER_PROOF = amdvi.Driver("USB_AUDIO", "xhci", FRAMES, REVOKED, DRIVER, check_driver)


def check_vtd(output):
    problem = vtd.check_evidence(DRIVER_PROOF, output)
    if problem:
        return problem
    # The whole audio proof ran on the translated addresses.
    sound, problem = amdvi.one(SOUND, output, "sound")
    if problem:
        return problem
    begin = output.index("WOLFOS_USB_AUDIO_IOMMU_BEGIN")
    return None if begin < sound.start() < DRIVER.search(output).start() else "VT-d evidence out of order"


def check_amdvi(output):
    return amdvi.check_evidence(DRIVER_PROOF, output)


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
