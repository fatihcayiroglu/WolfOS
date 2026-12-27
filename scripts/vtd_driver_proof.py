#!/usr/bin/env python3
"""The VT-d driver proof's evidence (ADR-0395), for the validators of the
drivers that run behind it.

`vtd_driver_proof.rs` maps the driver's frames at their own I/O virtual
addresses, runs the whole driver proof there without a fault, and then has
the live controller write to a canary outside the domain and to a frame just
revoked: the unit must record a denied write for each, and neither may change.
"""
import re

from amdvi_driver_proof import COMMON_FORBIDDEN, IOVA_BASE, PAGE, RAM_BYTES, Driver, one


def check_evidence(driver: Driver, output: str) -> str | None:
    tag, frames = driver.tag, driver.frames
    bdf = r"(00:[0-9a-f]{2}\.[0-7])"
    begin_line = re.compile(
        rf"(?m)^WOLFOS_{tag}_IOMMU_BEGIN bdf={bdf} unit=0x[0-9a-f]+ version=0x[0-9a-f]+ cap=0x[0-9a-f]+ "
        r"ecap=0x[0-9a-f]+ mgaw=([0-9]+) scope=(?:device|include_all) domain=1 iova_base=(0x[0-9a-f]+) "
        r"other_bus_masters_stopped=[0-9]+ fault_records=([0-9]+)\r?$"
    )
    ok_line = re.compile(
        rf"(?m)^WOLFOS_{tag}_IOMMU_OK bdf={bdf} sid=(0x[0-9a-f]{{4}}) canary=(0x[0-9a-f]+) bypass_fault=1 "
        r"bypass_reason=5 bypass_status=0x[0-9a-f]+ bypass_overflow=[01] canary_intact=1 read_after_fault=1 "
        r"revoked_iova=(0x[0-9a-f]+) revoke_fault=1 revoke_status=0x[0-9a-f]+ revoke_overflow=[01] "
        rf"revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked={frames} te=0 bus_master_left=0 "
        r"frames_returned=1 tables_returned=1 unmapped=1\r?$"
    )
    isolation_line = re.compile(
        rf"(?m)^WOLFOS_{tag}_IOMMU_ISOLATION bdf={bdf} before=000000 live=110111 live_permits=0 "
        r"live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none "
        rf"remapping_through_io=1 iotlb_queued={frames} iotlb_register={frames} iec_queued=1 remapping_off=1 "
        r"iqa_latched=[01] after=[01]00000 after_permits=0\r?$"
    )
    refused = tuple(f"WOLFOS_{tag}_IOMMU_{what}" for what in ("ERROR", "FAULT_MISMATCH", "FRAMES_KEPT"))
    for marker in refused + COMMON_FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    found = []
    for name, pattern in (("BEGIN", begin_line), ("DRIVER_OK", driver.line), ("OK", ok_line),
                          ("ISOLATION", isolation_line)):
        match, problem = one(pattern, output, name)
        if problem:
            return problem
        found.append(match)
    begin, line, ok, isolation = found
    if [m.start() for m in found] != sorted(m.start() for m in found):
        return "VT-d evidence out of order"
    if not begin[1] == ok[1] == isolation[1]:
        return "different PCI functions"
    device, function = begin[1][3:].split(".")
    if int(ok[2], 16) != int(device, 16) * 8 + int(function):
        return "wrong fault requester"
    if int(begin[2]) < 48 or int(begin[3], 16) != IOVA_BASE or int(begin[4]) < 1:
        return "wrong translation geometry"
    canary = int(ok[3], 16)
    if not 0 < canary < RAM_BYTES or canary % PAGE:
        return "invalid canary"
    if int(ok[4], 16) != IOVA_BASE + driver.revoked * PAGE:
        return "wrong revoked address"
    return driver.check_line(line)
