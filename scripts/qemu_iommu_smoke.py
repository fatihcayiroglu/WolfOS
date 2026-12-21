#!/usr/bin/env python3
"""Boot the isolated Intel VT-d probe on QEMU's emulated IOMMU."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_IOMMU_CAPS_OK "
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
DETECT = ("WOLFOS_IOMMU_DETECT backend=intel_vtd declared=1 verified=1 rejected=0 "
          "firmware_enabled=0 ready=1 reason=ok iommu_enabled=0 dma=0")
DETECT_UNIT = "WOLFOS_IOMMU_UNIT_OK index=0 backend=intel_vtd segment=0 "
DETECTED_VTD_BASE = "0xfed90000"
DETECT_UNIT_FIELDS = re.compile(
    rf"{DETECT_UNIT}base={DETECTED_VTD_BASE} version=[1-9]\.[0-9]+ guest_width=48 domains=[1-9][0-9]* "
    r"interrupt_remapping=1 firmware_enabled=0 readonly=1 uc=1 unmapped=1"
)
SMOKE_REGISTERS = "WOLFOS_QEMU_IOMMU_REGS "


def validate_detection(output: str) -> bool:
    """Boot detection must confirm the unit read-only before the proof touches it."""
    lines = output.splitlines()
    detect = [index for index, line in enumerate(lines) if line == DETECT]
    units = [index for index, line in enumerate(lines) if line.startswith(DETECT_UNIT)]
    registers = [index for index, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    return (
        len(detect) == 1
        and len(units) == 1
        and DETECT_UNIT_FIELDS.fullmatch(lines[units[0]]) is not None
        and len(registers) >= 1
        and units[0] < detect[0] < registers[0]
        and "WOLFOS_IOMMU_UNIT_REJECT" not in output
        and "WOLFOS_IOMMU_DETECT_ERROR" not in output
    )


BUS_MASTER_DISABLED = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"
PCI_QUIESCED = "WOLFOS_QEMU_IOMMU_PCI_QUIESCED "
HARDWARE_STEPS = "root_context=1 invalidation=1 dma_isolation=1 recovery=1 setup_writes=3 te=0 bme=0 test_dma_fault=1 production_dma=0"
STALE_FAULT = "WOLFOS_QEMU_IOMMU_STALE_FAULT"
STALE_REJECT = "WOLFOS_QEMU_IOMMU_STALE_REJECT_OK"
STALE_SUMMARY = f"{STALE_REJECT} stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0"
PROGRAM = "WOLFOS_QEMU_IOMMU_PROGRAM_OK"
IOTLB_EVIDENCE = "WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE"
ENDPOINT_RESOLVED = "WOLFOS_QEMU_IOMMU_ENDPOINT_RESOLVED"
ENDPOINT_RESOLVED_FIELDS = re.compile(
    r"WOLFOS_QEMU_IOMMU_ENDPOINT_RESOLVED device=([0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]) "
    r"unit=(0x[0-9a-f]+) claim=endpoint source=dmar"
)
PROGRAM_DEVICE = re.compile(r"WOLFOS_QEMU_IOMMU_PROGRAM_OK .*\bdevice=(\S+) ")
DOMAIN_RETIRED = "WOLFOS_QEMU_IOMMU_DOMAIN_RETIRED"
DOMAIN_RETIRED_LINE = (f"{DOMAIN_RETIRED} domain=1 unit={{base}} outstanding=0 released=1 "
                       "released_only_after_revoke=1 released_only_after_detach=1 "
                       "table_frames_released=4")
DOMAIN_DETACHED = "WOLFOS_QEMU_IOMMU_DOMAIN_DETACHED"
# ADR-0156: the retired device's context entry was cleared through the
# sealed producer (global context-cache, then domain IOTLB invalidation),
# and the EDU's next read of the once-mapped IOVA faulted as
# context-not-present (reason 2) rather than hitting a cached entry.
DOMAIN_DETACHED_FIELDS = re.compile(
    rf"{DOMAIN_DETACHED} domain=1 unit=(0x[0-9a-f]+) context_cleared=1 context_cache=device "
    r"iotlb=(domain|global) sealed=1 fsts=0x([0-9a-f]{1,8}) fault_addr=0x2000 reason=0x2 "
    r"context_not_present=1 fault_cleared=1 bme=0 te=0"
)
IOTLB_EVIDENCE_FIELDS = re.compile(
    r"WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE domain=1 unit=(0x[0-9a-f]+) publish=(domain|global) "
    r"revoke=(domain|global) sealed=1 caller_asserted=0 "
    # ADR-0155: QEMU's dma-drain property defaults on, so the unit
    # advertises read and write draining and both flushes must use it.
    r"publish_drain=rw revoke_drain=rw"
)
FAULT_FIELDS = re.compile(
    rf"{STALE_FAULT} fsts=0x([0-9a-f]{{1,8}}) fault_addr=0x([0-9a-f]{{1,16}}) "
    r"frcd=0x([0-9a-f]{1,16}) sid=0x([0-9a-f]{1,4}) reason=0x([0-9a-f]{1,2}) read_type=([01])"
)
# ADR-0182: the same stale-read record, consumed through the owner-bound
# VT-d fault producer that mints what driver supervision attributes.
FAULT_DRAIN = "WOLFOS_QEMU_IOMMU_FAULT_DRAIN"
FAULT_DRAIN_FIELDS = re.compile(
    rf"{FAULT_DRAIN} bound=1 faults=1 other=0 overflowed=0 truncated=0 "
    r"sid=0x([0-9a-f]{1,4}) addr=0x2000 reason=0x6 read=1 unit=(0x[0-9a-f]+) domain_named=0"
)
PROGRAM_FIELDS = re.compile(
    rf"{PROGRAM} root=0x[0-9a-f]{{1,16}} context=0x[0-9a-f]{{1,16}} "
    r"device=0000:([0-9a-f]{2}):([01][0-9a-f])\.([0-7]) "
    r"root_status=1 invalidation_complete=1 timeout_path=bounded_zero_budget te=0 bme=0"
)


FRAMES_IDENTIFIED = "WOLFOS_QEMU_IOMMU_FRAMES_IDENTIFIED"
FRAMES_IDENTIFIED_FIELDS = re.compile(
    rf"{FRAMES_IDENTIFIED} root=(0x[0-9a-f]{{1,16}}) context=(0x[0-9a-f]{{1,16}}) "
    r"table_pages=4 source=pmm wrong_frame=refused freed=refused"
)
PROGRAM_TABLES = re.compile(rf"{PROGRAM} root=(0x[0-9a-f]{{1,16}}) context=(0x[0-9a-f]{{1,16}}) ")


# ADR-0192: the supervisor's register readback against EDU's BAR0. The
# identification register (0x010000ed in QEMU 8.2.2 hw/misc/edu.c) must
# match through the function's own decoding BAR, and each refusal must
# fire: decode off, a wrong expected value, a window that is not the BAR,
# an offset past the window. Two reads for the match and two for the
# mismatch, none for any refusal before the reads.
REGISTER_READBACK = re.compile(
    r"WOLFOS_REGISTER_READBACK edu=00:02\.0 reader=bar_window decode_on_entry=([01]) decode_off_refused=1 "
    r"matched=1 mismatch_refused=1 foreign_window_refused=1 overlong_refused=1 "
    r"mmio_reads=4 command_restored=1"
)


def validate_register_readback(output: str) -> bool:
    lines = output.splitlines()
    readbacks = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_REGISTER_READBACK")]
    registers = [i for i, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    return (len(readbacks) == 1 and len(registers) == 1
            and REGISTER_READBACK.fullmatch(lines[readbacks[0]]) is not None
            and readbacks[0] < registers[0])


FUNCTION_PRESENCE = re.compile(
    r"WOLFOS_FUNCTION_PRESENCE edu=00:02\.0 admitted=present other_identity=changed "
    r"vacant=00:03\.0 vacant_result=absent"
)


def validate_function_presence(output: str) -> bool:
    """ADR-0194: once, after the register readback and before the unit
    registers, the kernel read EDU's configuration space and found it
    present against QEMU's documented edu identity, changed against the
    same tuple with another device id, and an empty slot absent."""
    lines = output.splitlines()
    presences = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_FUNCTION_PRESENCE")]
    readbacks = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_REGISTER_READBACK")]
    registers = [i for i, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    return (len(presences) == 1 and len(readbacks) == 1 and len(registers) == 1
            and FUNCTION_PRESENCE.fullmatch(lines[presences[0]]) is not None
            and readbacks[0] < presences[0] < registers[0])


def validate_frames_identified(output: str) -> bool:
    """ADR-0169: before any line that reports hardware programming or
    DMA, the kernel proved once, against the physical frame allocator,
    that the root, context and all four second-level table pages are the
    held frames their physical addresses name, and that a wrong frame
    and a freed frame are refused. The root and context it identified
    are the ones the smoke then programmed."""
    lines = output.splitlines()
    identified = [i for i, line in enumerate(lines) if FRAMES_IDENTIFIED in line]
    programs = [PROGRAM_TABLES.match(line) for line in lines if line.startswith(PROGRAM)]
    hardware = [i for i, line in enumerate(lines)
                if PROGRAM in line or IOTLB_EVIDENCE in line or STALE_FAULT in line]
    if len(identified) != 1 or len(programs) != 1 or programs[0] is None or not hardware:
        return False
    fields = FRAMES_IDENTIFIED_FIELDS.fullmatch(lines[identified[0]])
    return (fields is not None and identified[0] < min(hardware)
            and fields.group(1) == programs[0].group(1)
            and fields.group(2) == programs[0].group(2))


ISOLATION = "WOLFOS_QEMU_IOMMU_DMA_ISOLATION_OK "
SHUTDOWN = ("WOLFOS_QEMU_IOMMU_SHUTDOWN_VERIFIED base=0xfed90000 "
            "root_tokens_revoked=1 root_live=0")


MCFG_OK = re.compile(
    r"WOLFOS_ACPI_MCFG_OK regions=([1-8]) host_bridge_window=0x([0-9a-f]{1,16}) mapped=0 ecam=0"
)
MCFG_REGION = re.compile(
    r"WOLFOS_ACPI_MCFG_REGION segment=(\d+) buses=(\d+)-(\d+) base=0x([0-9a-f]{1,16}) mapped=0"
)


OWNERSHIP = re.compile(
    r"WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows=(\d+) iommu_units=(\d+) hpet_blocks=(\d+)"
    r" tpm=(none|fifo|crb_control|unlisted)"
)


def validate_mcfg_ownership(output: str, iommu_units: int) -> bool:
    """ECAM was checked against every owned register window before any
    configuration read (ADR-0131). On q35 those are the local APIC, the
    one I/O APIC, each declared IOMMU unit and the one HPET block QEMU
    declares at the kernel clock's fixed address (ADR-0136), so the
    count is exact. This flavour has no TPM, so the TPM must be reported
    absent and add no window (ADR-0147)."""
    lines = output.splitlines()
    owners = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_ACPI_MCFG_OWNERSHIP")]
    probes = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_ECAM_PROBE")]
    if len(owners) != 1 or len(probes) != 1 or owners[0] > probes[0]:
        return False
    match = OWNERSHIP.fullmatch(lines[owners[0]])
    return (match is not None and int(match.group(2)) == iommu_units
            and int(match.group(3)) == 1 and match.group(4) == "none"
            and int(match.group(1)) == 3 + iommu_units)


ECAM_PROBE = re.compile(
    r"WOLFOS_ECAM_PROBE bdf=0000:00:00\.0 id=0x([0-9a-f]{8}) class_rev=0x([0-9a-f]{8})"
    r" legacy_id=0x([0-9a-f]{8}) legacy_class_rev=0x([0-9a-f]{8}) match=([01])"
    r" ext_header=0x[0-9a-f]{8} readonly=1 unmapped=1"
)


def validate_ecam_probe(output: str) -> bool:
    """The host bridge reads the same through the read-only ECAM window
    as through legacy mechanism #1 (ADR-0128), and the window was
    unmapped again. The kernel's own match flag is not trusted alone:
    the four values are compared here too."""
    lines = [line for line in output.splitlines() if line.startswith("WOLFOS_ECAM_PROBE")]
    if len(lines) != 1:
        return False
    probe = ECAM_PROBE.fullmatch(lines[0])
    if probe is None:
        return False
    ecam_id, ecam_class, legacy_id, legacy_class, agree = probe.groups()
    return (agree == "1" and ecam_id == legacy_id and ecam_class == legacy_class
            and ecam_id != "ffffffff" and ecam_id[4:] != "ffff")


def validate_mcfg(output: str) -> bool:
    """q35 firmware's MCFG parses (ADR-0127): one summary, one region
    line per region, a segment-0 region from bus 0, and the host
    bridge window is that region's base. Nothing is mapped."""
    lines = output.splitlines()
    summaries = [MCFG_OK.fullmatch(line) for line in lines if line.startswith("WOLFOS_ACPI_MCFG_OK ")]
    regions = [MCFG_REGION.fullmatch(line) for line in lines if line.startswith("WOLFOS_ACPI_MCFG_REGION ")]
    if len(summaries) != 1 or None in summaries or None in regions:
        return False
    if "WOLFOS_ACPI_MCFG status=" in output or int(summaries[0].group(1)) != len(regions):
        return False
    window = int(summaries[0].group(2), 16)
    return any(
        int(r.group(1)) == 0 and int(r.group(2)) == 0 and int(r.group(4), 16) == window != 0
        and int(r.group(2)) <= int(r.group(3)) <= 255
        for r in regions
    )


def validate_shutdown(output: str) -> bool:
    """The owner's shutdown proof comes once, after the last DMA test."""
    lines = output.splitlines()
    isolation = [i for i, line in enumerate(lines) if line.startswith(ISOLATION)]
    shutdown = [i for i, line in enumerate(lines) if "SHUTDOWN_VERIFIED" in line]
    # The isolation stage must also clear the fault it recorded, so the
    # interrupt-remapping stages after shutdown start from a clean FSTS.
    return (len(isolation) == 1 and len(shutdown) == 1
            and lines[isolation[0]].endswith(" fault_cleared=1")
            and lines[shutdown[0]] == SHUTDOWN and isolation[0] < shutdown[0])


IR_ENABLE = "WOLFOS_QEMU_IOMMU_IR_ENABLE_OK "
IR_ENABLE_FIELDS = re.compile(
    rf"{IR_ENABLE}base=0xfed90000 irta=0x([0-9a-f]{{1,16}}) iqa=0x([0-9a-f]{{1,16}}) entries=256 "
    r"gsts=0x47000000 ecap_qi=1 ecap_ir=1 qies=1 irtps=1 ires=1 iec_global_queued=1 "
    r"wait_status=1 iqh=0x20"
)
IR_REFUSED = "WOLFOS_QEMU_IOMMU_IR_REENABLE_REFUSED reason=UnitAlreadyEnabled ires=1"
IR_DISABLED = ("WOLFOS_QEMU_IOMMU_IR_DISABLE_VERIFIED base=0xfed90000 gsts=0x41000000 "
               "ires=0 qies=0 irtps_latched=1 ir_tokens_revoked=1 ir_live=0")
IR_NEGATIVES = ("WOLFOS_QEMU_IOMMU_IR_NEGATIVES_OK stale_token=BasesVerificationFailed "
                "latched_reenable=DeviceMismatch ir_live=0")
# Remapped EDU MSI (ADR-0124): IRTE 7 = present, vector 0x61, fixed,
# physical, edge, xAPIC destination 0 in bits 47:40; SVT=1/SQ=0 with
# EDU's requester-id 00:02.0 = 0x10. The MSI is the remappable form
# of index 7 with SHV and data 0. QEMU's IR faults land in FRCD 0
# with the index in low-qword bits 63:48 and F, reason and SID in
# the high qword.
IR_MSI_REMAPPED = ("WOLFOS_QEMU_IOMMU_IR_MSI_REMAPPED edu=00:02.0 sid=0x10 index=7 "
                   "msi_addr=0xfee000f8 msi_data=0x0 irte_lo=0x610001 irte_hi=0x40010 "
                   "vector=0x61 apic_id=0 irr_latched=1 delivered=1 eoi=1 fsts=0x0")
IR_MSI_BLOCKED = ("WOLFOS_QEMU_IOMMU_IR_MSI_BLOCKED reason=0x22 index=7 sid=0x10 fsts=0x2 "
                  "frcd_lo=0x7000000000000 frcd_hi=0x8000002200000010 irr=0 delivered=0 "
                  "fault_cleared=1")
IR_MSI_SID_BLOCKED = ("WOLFOS_QEMU_IOMMU_IR_MSI_SID_BLOCKED reason=0x26 index=7 sid=0x10 "
                      "irte_sid=0x11 fsts=0x2 frcd_hi=0x8000002600000010 irr=0 delivered=0 "
                      "fault_cleared=1")
IR_MSI_RESTORED = re.compile(
    r"WOLFOS_QEMU_IOMMU_IR_MSI_RESTORED msi=0 bme=0 svr_saved=0x([0-9a-f]{1,8}) "
    r"svr_restored=0x([0-9a-f]{1,8}) "
    r"pic_restored=1 lapic_unmapped=1 irte_present=0"
)


def validate_interrupt_remapping(output: str) -> bool:
    """IR enable, refusal, the remapped-MSI proof, the translation-under-IR
    stage, disable and negatives come once each, in order, after the
    domain detach and before the root shutdown (ADR-0166: IR runs while
    the root table is still live, and the shutdown tolerates the IRTPS
    it leaves latched)."""
    lines = output.splitlines()

    def only(predicate):
        found = [i for i, line in enumerate(lines) if predicate(line)]
        return found[0] if len(found) == 1 else None

    root = only(lambda line: line == SHUTDOWN)
    detached = only(lambda line: line.startswith(DOMAIN_DETACHED + " "))
    enable = only(lambda line: "IR_ENABLE_OK" in line)
    refused = only(lambda line: "IR_REENABLE_REFUSED" in line)
    remapped = only(lambda line: "IR_MSI_REMAPPED" in line)
    blocked = only(lambda line: "IR_MSI_BLOCKED" in line)
    sid_blocked = only(lambda line: "IR_MSI_SID_BLOCKED" in line)
    restored = only(lambda line: "IR_MSI_RESTORED" in line)
    under_ir = only(lambda line: line.startswith(QI_ATTACH + " "))
    te_off = only(lambda line: line.startswith(TE_OFF_UNDER_IR + " "))
    disabled = only(lambda line: "IR_DISABLE_VERIFIED" in line)
    negatives = only(lambda line: "IR_NEGATIVES_OK" in line)
    stages = (detached, enable, refused, remapped, blocked, sid_blocked, restored, under_ir, te_off,
              disabled, negatives, root)
    if None in stages or list(stages) != sorted(stages):
        return False
    svr = IR_MSI_RESTORED.fullmatch(lines[restored])
    # The stage leaves the LAPIC SVR exactly as it found it. Whether
    # the APIC was software-enabled before the stage is the boot's
    # business (CI's first run read 0x1ff), not this stage's.
    if svr is None or int(svr.group(1), 16) != int(svr.group(2), 16):
        return False
    fields = IR_ENABLE_FIELDS.fullmatch(lines[enable])
    if fields is None:
        return False
    irta, iqa = (int(value, 16) for value in fields.groups())
    # 256 entries (size field 7) in a 4 KiB frame; a 256-slot queue
    # (QS 0, 128-bit descriptors) in another frame.
    return (
        irta & 0xfff == 7 and iqa & 0xfff == 0 and irta >> 12 != iqa >> 12
        and lines[refused] == IR_REFUSED
        and lines[remapped] == IR_MSI_REMAPPED
        and lines[blocked] == IR_MSI_BLOCKED
        and lines[sid_blocked] == IR_MSI_SID_BLOCKED
        and lines[disabled] == IR_DISABLED
        and lines[negatives] == IR_NEGATIVES
    )


# ADR-0190: the I/O APIC's interrupt through VT-d remapping. QEMU
# 8.2.2's DMAR lists the I/O APIC (id 0) at bus 0xff, devfn 00.0
# (`build_dmar_q35`), so its source-id is 0xff00. COM1's IRQ 4 has no
# override (GSI 4, pin 4 of the I/O APIC at 0xfec00000). The IRTE at
# index 0x2a holds vector 0x61, xAPIC destination 0 and SVT=1/SQ=0 with
# sid 0xff00; the entry is the remappable form of index 0x2a (bit 48,
# 0x2a << 49) with the pin as subhandle in the vector field, which QEMU
# sends as address 0xfee00550, data 0x4. QEMU gives the I/O APIC's
# write no requester id, so the fault record's source-id is reported
# and only checked to agree with the raw record.
DMAR_IOAPIC_SCOPES = "WOLFOS_QEMU_IOMMU_DMAR_IOAPIC_SCOPES count=1"
IOAPIC_ROUTE = re.compile(
    r"WOLFOS_QEMU_IOMMU_IOAPIC_ROUTE isa_irq=4 gsi=4 flags=0x0 ioapic_id=0 base=0xfec00000 "
    r"gsi_base=0 pin=4 entries=24 sid=0xff00 source=dmar unit=0xfed90000 active_low=0 level=0 "
    r"pins_masked=24 rte_saved=0x([0-9a-f]{1,16})"
)
IOAPIC_REMAPPED = ("WOLFOS_QEMU_IOMMU_IOAPIC_REMAPPED pin=4 index=0x2a sid=0xff00 "
                   "irte_lo=0x610001 irte_hi=0x4ff00 rte=0x55000000000004 msi_addr=0xfee00550 "
                   "msi_data=0x4 vector=0x61 apic_id=0 delivered=1 fsts=0x0")
IOAPIC_BLOCKED = re.compile(
    r"WOLFOS_QEMU_IOMMU_IOAPIC_BLOCKED reason=0x22 index=0x2a fsts=0x2 "
    r"frcd_lo=0x2a000000000000 frcd_hi=0x80000022([0-9a-f]{8}) fault_sid=0x([0-9a-f]{1,4}) "
    r"irr=0 delivered=0 total_delivered=1 fault_cleared=1"
)
IOAPIC_RESTORED = re.compile(
    r"WOLFOS_QEMU_IOMMU_IOAPIC_RESTORED rte=0x([0-9a-f]{1,16}) pins_masked=24 uart_ier=0 "
    r"irte_present=0 svr_restored=1 pic_restored=1 lapic_unmapped=1 ioapic_unmapped=1"
)


def validate_ioapic_remapping(output: str) -> bool:
    """ADR-0190: the DMAR's I/O APIC scope is read once during the ACPI
    walk; with IR live and after the EDU MSI stage, COM1's I/O APIC
    entry is delivered through the IRTE for the DMAR source-id, then
    blocked with a not-present fault for that index once the IRTE is
    gone, and the entry, still masked, is restored to its saved value,
    before the translation-under-IR stage."""
    lines = output.splitlines()

    def only(predicate):
        found = [i for i, line in enumerate(lines) if predicate(line)]
        return found[0] if len(found) == 1 else None

    scopes = only(lambda line: "DMAR_IOAPIC_SCOPES" in line)
    enable = only(lambda line: "IR_ENABLE_OK" in line)
    msi_restored = only(lambda line: "IR_MSI_RESTORED" in line)
    route = only(lambda line: "IOAPIC_ROUTE" in line)
    remapped = only(lambda line: "IOAPIC_REMAPPED" in line)
    blocked = only(lambda line: "IOAPIC_BLOCKED" in line)
    restored = only(lambda line: "IOAPIC_RESTORED" in line)
    under_ir = only(lambda line: line.startswith(QI_ATTACH + " "))
    stages = (scopes, enable, msi_restored, route, remapped, blocked, restored, under_ir)
    if None in stages or list(stages) != sorted(stages):
        return False
    route_fields = IOAPIC_ROUTE.fullmatch(lines[route])
    blocked_fields = IOAPIC_BLOCKED.fullmatch(lines[blocked])
    restored_fields = IOAPIC_RESTORED.fullmatch(lines[restored])
    if (lines[scopes] != DMAR_IOAPIC_SCOPES or route_fields is None or blocked_fields is None
            or restored_fields is None or lines[remapped] != IOAPIC_REMAPPED):
        return False
    saved = int(route_fields.group(1), 16)
    record_low, fault_sid = (int(value, 16) for value in blocked_fields.groups())
    # The saved entry was masked; the restore brought it back exactly
    # (read-only delivery-status and remote-IRR bits 12 and 14 aside).
    return (
        saved & (1 << 16) != 0
        and int(restored_fields.group(1), 16) & ~0x5000 == saved & ~0x5000
        and record_low >> 16 == 0 and record_low == fault_sid
    )


# ADR-0166: one whole domain lifecycle on the EDU with interrupt
# remapping live, so every invalidation goes through the queue. GSTS
# 0x47000000 is RTPS, QIES, IRES and IRTPS; 0xc7000000 adds TES.
QI_ATTACH = "WOLFOS_QEMU_IOMMU_QI_ATTACH"
QI_ATTACH_LINE = (f"{QI_ATTACH} domain=1 unit=0xfed90000 context_cache=global queued=1 sealed=1 "
                  "gsts=0x47000000")
TE_UNDER_IR = "WOLFOS_QEMU_IOMMU_TE_UNDER_IR gsts=0xc7000000 tes=1 rtps=1 qies=1 irtps=1 ires=1"
QI_COPY = "WOLFOS_QEMU_IOMMU_QI_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0"
QI_IOTLB = ("WOLFOS_QEMU_IOMMU_QI_IOTLB_EVIDENCE domain=1 unit=0xfed90000 publish=domain "
            "revoke=domain queued=1 sealed=1 caller_asserted=0 publish_drain=rw revoke_drain=rw")
QI_STALE_FAULT = "WOLFOS_QEMU_IOMMU_QI_STALE_FAULT"
QI_STALE_FIELDS = re.compile(
    rf"{QI_STALE_FAULT} fsts=0x([0-9a-f]{{1,8}}) fault_addr=0x2000 frcd=0x([0-9a-f]{{1,16}}) "
    r"reason=0x6 read_type=1 stale_write_blocked=1 fault_cleared=1 bme=0"
)
QI_DETACHED = "WOLFOS_QEMU_IOMMU_QI_DOMAIN_DETACHED"
QI_DETACHED_FIELDS = re.compile(
    rf"{QI_DETACHED} domain=1 unit=0xfed90000 context_cache=device iotlb=domain queued=1 "
    r"sealed=1 fsts=0x([0-9a-f]{1,8}) fault_addr=0x2000 reason=0x2 context_not_present=1 "
    r"fault_cleared=1 bme=0"
)
QI_RETIRED = ("WOLFOS_QEMU_IOMMU_QI_DOMAIN_RETIRED domain=1 outstanding=0 "
              "released_only_after_detach=1 reused=1 table_frames_released=4")
TE_OFF_UNDER_IR = "WOLFOS_QEMU_IOMMU_TE_OFF_UNDER_IR"
TE_OFF_LINE = (f"{TE_OFF_UNDER_IR} gsts=0x47000000 tes=0 qies=1 irtps=1 ires=1 "
               "target_released=1 bme=0")


def validate_translation_under_ir(output: str) -> bool:
    """ADR-0166: with IR live, the EDU was attached through a queued
    context-cache flush, translation came up with QIE and IRE kept, the
    mapping was published and revoked through queued domain-IOTLB
    flushes, the stale read faulted at the revoked IOVA from the EDU's
    requester id and the stale write was blocked, the queued detach made
    the next read fault as context-not-present, the id was released only
    with that detach, and translation went off with IR kept. Each line
    once, in that order, with exact fields."""
    lines = output.splitlines()

    def only(predicate):
        found = [i for i, line in enumerate(lines) if predicate(line)]
        return found[0] if len(found) == 1 else None

    order = (
        only(lambda line: line.startswith(QI_ATTACH + " ")),
        only(lambda line: line.startswith("WOLFOS_QEMU_IOMMU_TE_UNDER_IR ")),
        only(lambda line: line.startswith("WOLFOS_QEMU_IOMMU_QI_AUTHORIZED_COPY_OK ")),
        only(lambda line: line.startswith("WOLFOS_QEMU_IOMMU_QI_IOTLB_EVIDENCE ")),
        only(lambda line: line.startswith(QI_STALE_FAULT + " ")),
        only(lambda line: line.startswith(QI_DETACHED + " ")),
        only(lambda line: line.startswith("WOLFOS_QEMU_IOMMU_QI_DOMAIN_RETIRED ")),
        only(lambda line: line.startswith(TE_OFF_UNDER_IR + " ")),
    )
    programs = [PROGRAM_FIELDS.fullmatch(line) for line in lines if line.startswith(PROGRAM)]
    if None in order or list(order) != sorted(order) or len(programs) != 1 or programs[0] is None:
        return False
    attach, te_on, copy, iotlb, stale, detached, retired, te_off = (lines[i] for i in order)
    stale_fields = QI_STALE_FIELDS.fullmatch(stale)
    detached_fields = QI_DETACHED_FIELDS.fullmatch(detached)
    if stale_fields is None or detached_fields is None:
        return False
    bus, device, function = (int(value, 16) for value in programs[0].groups())
    sid = (bus << 8) | (device << 3) | function
    fsts, record = (int(value, 16) for value in stale_fields.groups())
    # FRCD F and T (a present read fault), the EDU's requester id and
    # reason 6 (read permission) from the raw record itself.
    return (attach == QI_ATTACH_LINE and te_on == TE_UNDER_IR and copy == QI_COPY
            and iotlb == QI_IOTLB and retired == QI_RETIRED and te_off == TE_OFF_LINE
            and fsts & 0x3 == 0x2 and record >> 62 == 0x3 and record & 0xffff == sid
            and (record >> 32) & 0xff == 6
            and int(detached_fields.group(1), 16) & 0x3 == 0x2)


def validate_stale_fault(output: str) -> bool:
    lines = output.splitlines()
    fault_indices = [i for i, line in enumerate(lines) if STALE_FAULT in line]
    summary_indices = [i for i, line in enumerate(lines) if STALE_REJECT in line]
    program_indices = [i for i, line in enumerate(lines) if PROGRAM in line]
    if len(fault_indices) != 1 or len(summary_indices) != 1 or len(program_indices) != 1:
        return False
    fault_index, summary_index, program_index = (
        fault_indices[0], summary_indices[0], program_indices[0]
    )
    if not fault_index < summary_index < program_index or lines[summary_index] != STALE_SUMMARY:
        return False
    fault = FAULT_FIELDS.fullmatch(lines[fault_index])
    program = PROGRAM_FIELDS.fullmatch(lines[program_index])
    if fault is None or program is None:
        return False

    status, address, record, sid, reason, read_type = (int(value, 16) for value in fault.groups())
    bus, device, function = (int(value, 16) for value in program.groups())
    expected_sid = (bus << 8) | (device << 3) | function
    # FRCD.F/T indicate a present read fault. Use the SID and reason from
    # that same raw record and match them against its decoded fields.
    return (status & 0x3 == 0x2 and address == 0x2000
            and record >> 62 == 0x3 and sid == (record & 0xffff) == expected_sid
            and reason == ((record >> 32) & 0xff) == 6 and read_type == 1)


def validate_fault_drain(output: str) -> bool:
    """ADR-0182: the stale-read record was consumed exactly once through
    the owner-bound producer, after the raw record was reported and before
    the stale-rejection summary, on the detected unit, for the same
    requester the raw record named, with no domain asserted by the record."""
    lines = output.splitlines()
    drains = [i for i, line in enumerate(lines) if FAULT_DRAIN in line]
    faults = [i for i, line in enumerate(lines) if STALE_FAULT in line]
    summaries = [i for i, line in enumerate(lines) if STALE_REJECT in line]
    if len(drains) != 1 or len(faults) != 1 or len(summaries) != 1:
        return False
    drain = FAULT_DRAIN_FIELDS.fullmatch(lines[drains[0]])
    fault = FAULT_FIELDS.fullmatch(lines[faults[0]])
    if drain is None or fault is None:
        return False
    return (faults[0] < drains[0] < summaries[0]
            and drain.group(2) == DETECTED_VTD_BASE
            and int(drain.group(1), 16) == int(fault.group(4), 16))


def validate_iotlb_evidence(output: str) -> bool:
    """ADR-0140: both the publish and the revoke were completed through the
    sealed domain-IOTLB flush producer (domain or global actual
    granularity), exactly once, before the stale-translation fault proof."""
    lines = output.splitlines()
    evidence = [i for i, line in enumerate(lines) if IOTLB_EVIDENCE in line]
    faults = [i for i, line in enumerate(lines) if STALE_FAULT in line]
    if len(evidence) != 1 or len(faults) != 1:
        return False
    fields = IOTLB_EVIDENCE_FIELDS.fullmatch(lines[evidence[0]])
    # ADR-0141: the flushed unit is the one boot detection resolved for
    # the endpoint, not merely some unit.
    detected = [line for line in lines if line.startswith(DETECT_UNIT)]
    if (fields is None or len(detected) != 1
            or DETECT_UNIT_FIELDS.fullmatch(detected[0]) is None):
        return False
    return fields.group(1) == DETECTED_VTD_BASE and evidence[0] < faults[0]


def validate_endpoint_resolved(output: str) -> bool:
    """ADR-0143: the test endpoint was resolved from a DMAR endpoint
    claim exactly once, to the detected unit, before any line that
    reports hardware programming or DMA, and it is the device the smoke
    then programmed."""
    lines = output.splitlines()
    resolved = [i for i, line in enumerate(lines) if ENDPOINT_RESOLVED in line]
    programs = [PROGRAM_DEVICE.match(line) for line in lines if PROGRAM in line]
    hardware = [i for i, line in enumerate(lines)
                if PROGRAM in line or IOTLB_EVIDENCE in line or STALE_FAULT in line]
    if len(resolved) != 1 or len(programs) != 1 or programs[0] is None or not hardware:
        return False
    fields = ENDPOINT_RESOLVED_FIELDS.fullmatch(lines[resolved[0]])
    return (fields is not None and resolved[0] < min(hardware)
            and fields.group(2) == DETECTED_VTD_BASE
            and fields.group(1) == programs[0].group(1))


ISOLATION_ENTRY = "WOLFOS_DMA_ISOLATION "
ISOLATION_ENTRY_FIELDS = re.compile(
    r"WOLFOS_DMA_ISOLATION bdf=([0-9a-f]{2}:[0-9a-f]{2}\.[0-7]) claim=(\w+) unit=(0x[0-9a-f]+) "
    r"group_complete=([01]) members=(\d+) unit_verified=([01]) translating=([01]) ir=([01]) "
    r"evidence=([01]{6}) first_missing=(\w+) permits=0"
)
ISOLATION_MAP = "WOLFOS_DMA_ISOLATION_MAP "
ISOLATION_MAP_FIELDS = re.compile(
    r"WOLFOS_DMA_ISOLATION_MAP backend=(\w+) functions=(\d+) named=(\d+) catch_all=(\d+) "
    r"unclaimed=(\d+) refused=(\d+) group_complete=(\d+) unit_unverified=(\d+) translating=(\d+) "
    r"ir=(\d+) attached=(\d+) permits=(\d+) dma=0"
)
# The boot map prints at most this many per-function lines.
ISOLATION_LINES = 24


def _map_functions(summary: re.Match) -> int:
    """The isolation map summary's function count."""
    return int(summary.group(2))


READINESS = "WOLFOS_DMA_READINESS "
READINESS_FIELDS = re.compile(
    r"WOLFOS_DMA_READINESS functions=(\d+) quiesced=(\d+) bus_master=(\d+) interrupts_unmasked=(\d+) "
    r"pending=(\d+) unreadable=(\d+) phantom=(\d+) aliases_unreadable=(\d+) groups_complete=(\d+) "
    r"groups_isolating=(\d+) groups_refused=(\d+) dma=0"
)


def validate_dma_readiness(output: str) -> bool:
    """ADR-0327: the isolation map's own walk measured every function it
    classified once, read-only. Each function lands in exactly one quiet
    state, and since QEMU's firmware tables enumerate no complete
    isolation group, no group hardware audit runs and none is reported.
    Whatever the device states, nothing permits DMA."""
    lines = output.splitlines()
    maps = [index for index, line in enumerate(lines) if line.startswith(ISOLATION_MAP)]
    found = [index for index, line in enumerate(lines) if line.startswith(READINESS)]
    if (len(maps) != 1 or len(found) != 1 or found[0] < maps[0]
            or "WOLFOS_DMA_READINESS_ERROR" in output
            or "WOLFOS_DMA_GROUP_READINESS" in output):
        return False
    summary = ISOLATION_MAP_FIELDS.fullmatch(lines[maps[0]])
    fields = READINESS_FIELDS.fullmatch(lines[found[0]])
    if summary is None or fields is None:
        return False
    (functions, quiesced, bus_master, unmasked, pending, unreadable, phantom, aliases_unreadable,
     groups, isolating, refused) = (int(value) for value in fields.groups())
    return (functions == _map_functions(summary)
            and quiesced + bus_master + unmasked + pending + unreadable == functions
            and phantom + aliases_unreadable <= functions
            and (groups, isolating, refused) == (0, 0, 0))


def validate_isolation_map(output: str) -> bool:
    """ADR-0319: right after detection, every PCI function is mapped to the
    DMAR unit that names it by endpoint scope (QEMU's DMAR lists each
    device and adds an I/O APIC scope, so no group is complete). With
    translation off, every function's evidence is empty and nothing is
    permitted, and the EDU endpoint the proof later programs is one of
    them."""
    lines = output.splitlines()
    detect = [index for index, line in enumerate(lines) if line == DETECT]
    maps = [index for index, line in enumerate(lines) if line.startswith(ISOLATION_MAP)]
    entries = [(index, ISOLATION_ENTRY_FIELDS.fullmatch(line))
               for index, line in enumerate(lines) if line.startswith(ISOLATION_ENTRY)]
    programs = [PROGRAM_DEVICE.match(line) for line in lines if PROGRAM in line]
    hardware = [index for index, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    if (len(detect) != 1 or len(maps) != 1 or not entries or not hardware
            or len(programs) != 1 or programs[0] is None
            or any(fields is None for _, fields in entries)
            or "WOLFOS_DMA_ISOLATION_ERROR" in output
            or "WOLFOS_DMA_ISOLATION_MAP_ERROR" in output):
        return False
    summary = ISOLATION_MAP_FIELDS.fullmatch(lines[maps[0]])
    if summary is None:
        return False
    functions = int(summary.group(2))
    if (summary.group(1) != "intel_vtd" or functions < 4
            or summary.groups()[2:] != (str(functions), "0", "0", "0", "0", "0", "0", "0", "0", "0")
            or len(entries) != min(functions, ISOLATION_LINES)):
        return False
    first, last = entries[0][0], entries[-1][0]
    if not (detect[0] < first and last < maps[0] < min(hardware)):
        return False
    seen = set()
    for _, fields in entries:
        bdf, claim, unit, complete, members, verified, translating, ir, evidence, missing = fields.groups()
        if (claim != "endpoint" or unit != DETECTED_VTD_BASE or complete != "0"
                or int(members) < 1 or verified != "1" or translating != "0" or ir != "0"
                or evidence != "000000" or missing != "remapping_table_valid" or bdf in seen):
            return False
        seen.add(bdf)
    return programs[0].group(1)[len("0000:"):] in seen


def validate_domain_retired(output: str) -> bool:
    """ADR-0142/0156: the test domain's id went back to its allocator
    exactly once, after the revocation and its stale-fault proof, with
    nothing outstanding, on the detected unit, and only after the device
    was detached from it: the detach comes after the last stage that
    uses the device's context entry and before the owner's shutdown."""
    lines = output.splitlines()
    retired = [i for i, line in enumerate(lines) if DOMAIN_RETIRED in line]
    detached = [i for i, line in enumerate(lines) if DOMAIN_DETACHED in line]
    faults = [i for i, line in enumerate(lines) if STALE_FAULT in line]
    isolation = [i for i, line in enumerate(lines) if line.startswith(ISOLATION)]
    shutdown = [i for i, line in enumerate(lines) if "SHUTDOWN_VERIFIED" in line]
    if (len(retired) != 1 or len(detached) != 1 or len(faults) != 1 or len(isolation) != 1
            or len(shutdown) != 1):
        return False
    fields = DOMAIN_DETACHED_FIELDS.fullmatch(lines[detached[0]])
    return (fields is not None and fields.group(1) == DETECTED_VTD_BASE
            and int(fields.group(3), 16) & 0x3 == 0x2
            and faults[0] < isolation[0] < detached[0] < retired[0] < shutdown[0]
            and lines[retired[0]] == DOMAIN_RETIRED_LINE.format(base=DETECTED_VTD_BASE))


def main(argv=None) -> int:
    arguments = sys.argv[1:] if argv is None else argv
    if len(arguments) != 1 or not Path(arguments[0]).is_file():
        print("Usage: qemu_iommu_smoke.py ISO")
        return 2

    with tempfile.TemporaryDirectory(prefix="wolfos-iommu-") as directory:
        serial_log = Path(directory) / "serial.log"
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults",
            "-m", "512M", "-smp", "1",
            "-vga", "std",
            "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
            "-device", "edu",
            "-cdrom", str(Path(arguments[0]).resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(
                command, capture_output=True, timeout=90, check=False,
            )
        except (FileNotFoundError, subprocess.TimeoutExpired) as error:
            print(f"FAIL: QEMU Intel VT-d probe: {error}")
            print(serial_log.read_text(errors="replace") if serial_log.exists() else "")
            return 1

        output = serial_log.read_text(errors="replace") if serial_log.exists() else ""
        print(output)
        if (
            SUCCESS not in output
            or not validate_detection(output)
            or "dma=0" not in output
            or FAIL_CLOSED_POLICY not in output
            or BUS_MASTER_DISABLED not in output
            or output.count(PCI_QUIESCED) < 2
            or HARDWARE_STEPS not in output
            or "WOLFOS_QEMU_IOMMU_REVOKE_OK domain=1 publish_iotlb=1 revoke_iotlb=1 target_released=1 bme=0 te=0" not in output
            or "WOLFOS_QEMU_IOMMU_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0 te=0" not in output
            or not validate_stale_fault(output)
            or not validate_fault_drain(output)
            or not validate_iotlb_evidence(output)
            or not validate_domain_retired(output)
            or not validate_endpoint_resolved(output)
            or not validate_isolation_map(output)
            or not validate_dma_readiness(output)
            or not validate_frames_identified(output)
            or not validate_register_readback(output)
            or not validate_function_presence(output)
            or not validate_shutdown(output)
            or not validate_interrupt_remapping(output)
            or not validate_translation_under_ir(output)
            or not validate_ioapic_remapping(output)
            or not validate_mcfg(output)
            or not validate_ecam_probe(output)
            or not validate_mcfg_ownership(output, 1)
            or "bme_disabled=1 te_disabled=1" not in output
            or "WOLFOS_QEMU_IOMMU_TIMEOUT_RECOVERY_OK injected=zero_budget te=0 bme=0" not in output
            or "iommu_enabled=1" in output
            or "WOLFOS_QEMU_IOMMU_FAIL" in output
            or result.returncode != 33
        ):
            print(f"FAIL: no complete VT-d/EDU isolation proof; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1

    print("PASS: QEMU ACPI DMAR, VT-d root/context whose pages the frame allocator identified, authorized EDU copy, domain IOTLB revocation, "
          "hardware stale-translation rejection, plus an EDU DMA fault record; the retired domain "
          "id released only after a sealed context-entry detach whose next EDU read faulted as "
          "context-not-present; EDU bus mastering "
          "and translation restored off; interrupt remapping enabled through queued invalidation; "
          "with it live, COM1's I/O APIC interrupt remapped through the IRTE for its DMAR source-id and "
          "blocked once that IRTE was removed, a second EDU domain attached, translated, revoked with a stale-read fault, "
          "detached with a context-not-present fault and released, all through queued "
          "invalidation, translation switched off with remapping kept; remapping verified "
          "disabled; the unit owner's shutdown proof revoked its root token; the driver register "
          "readback matched EDU's identification register through its own BAR0 and refused "
          "decode-off, mismatch, foreign-window and overlong checks; the function presence read "
          "found EDU present against QEMU's edu identity, changed against another device id, and "
          "an empty slot absent.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
