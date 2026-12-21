#!/usr/bin/env python3
"""Boot the isolated AMD-Vi DMA revocation proof in QEMU."""

import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path


SUCCESS = "WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 authorized_dma=1 revoked_dma_denied=1 event_log_clean=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 event_log_enabled=0 bus_master=0"
FAIL_CLOSED_POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
DETECT = ("WOLFOS_IOMMU_DETECT backend=amd_vi declared=1 verified=1 rejected=0 "
          "firmware_enabled=0 ready=1 reason=ok iommu_enabled=0 dma=0")
DETECT_UNIT = "WOLFOS_IOMMU_UNIT_OK index=0 backend=amd_vi segment=0 "
DETECT_UNIT_FIELDS = re.compile(
    rf"{DETECT_UNIT}base=0xfed80000 efr=0x[0-9a-f]{{1,16}} host_levels=6 "
    r"firmware_enabled=0 readonly=1 uc=1 unmapped=1"
)
SMOKE_REGISTERS = "WOLFOS_QEMU_AMDVI_REGS "


def shutdown_precedes_release(output: str) -> bool:
    """Frames may be released only after the sealed shutdown readback proof."""
    lines = output.splitlines()
    shutdown = [index for index, line in enumerate(lines) if line == SHUTDOWN_VERIFIED]
    released = [index for index, line in enumerate(lines) if line == FRAMES_RELEASED]
    return len(shutdown) == 1 and len(released) == 1 and shutdown[0] < released[0]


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


ENDPOINT_RESOLVED = "WOLFOS_QEMU_AMDVI_ENDPOINT_RESOLVED "
ENDPOINT_RESOLVED_FIELDS = re.compile(
    r"WOLFOS_QEMU_AMDVI_ENDPOINT_RESOLVED device=0000:[0-9a-f]{2}:[0-1][0-9a-f]\.[0-7] "
    r"unit=0xfed80000 claim=specific source=ivrs"
)


ISOLATION_ENTRY = "WOLFOS_DMA_ISOLATION "
ISOLATION_ENTRY_FIELDS = re.compile(
    r"WOLFOS_DMA_ISOLATION bdf=([0-9a-f]{2}:[0-9a-f]{2}\.[0-7]) claim=(\w+) unit=(0x[0-9a-f]+) "
    r"group_complete=([01]) members=(\d+) unit_verified=([01]) translating=([01]) ir=([01]) "
    r"evidence=([01]{6}) first_missing=(\w+) permits=0"
)
ISOLATION_MAP = "WOLFOS_DMA_ISOLATION_MAP "
ISOLATION_MAP_FIELDS = re.compile(
    r"WOLFOS_DMA_ISOLATION_MAP backend=amd_vi functions=(\d+) named=(\d+) catch_all=(\d+) "
    r"unclaimed=(\d+) refused=0 group_complete=(\d+) unit_unverified=0 translating=0 "
    r"ir=0 attached=0 permits=0 dma=0"
)
ISOLATION_LINES = 24


def _map_functions(summary: re.Match) -> int:
    """The isolation map summary's function count."""
    return int(summary.group(1))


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
    """ADR-0319: after detection every PCI function is mapped through the
    IVRS to the detected unit or left unclaimed, none refused; the unit is
    not translating, AMD-Vi has no verified remapping producer, and no
    function's evidence permits DMA."""
    lines = output.splitlines()
    detect = [index for index, line in enumerate(lines) if line == DETECT]
    maps = [index for index, line in enumerate(lines) if line.startswith(ISOLATION_MAP)]
    entries = [(index, ISOLATION_ENTRY_FIELDS.fullmatch(line))
               for index, line in enumerate(lines) if line.startswith(ISOLATION_ENTRY)]
    if (len(detect) != 1 or len(maps) != 1 or any(fields is None for _, fields in entries)
            or "WOLFOS_DMA_ISOLATION_ERROR" in output
            or "WOLFOS_DMA_ISOLATION_MAP_ERROR" in output):
        return False
    summary = ISOLATION_MAP_FIELDS.fullmatch(lines[maps[0]])
    if summary is None:
        return False
    functions, named, catch_all, unclaimed, _ = map(int, summary.groups())
    if (named < 1 or named + catch_all + unclaimed != functions
            or len(entries) != min(functions, ISOLATION_LINES)
            or not all(detect[0] < index < maps[0] for index, _ in entries)):
        return False
    for _, fields in entries:
        _, claim, unit, _, _, verified, translating, ir, evidence, _ = fields.groups()
        if claim == "unclaimed":
            if unit != "0x0" or verified != "0":
                return False
        elif claim not in ("specific", "all") or unit != "0xfed80000" or verified != "1":
            return False
        if translating != "0" or ir != "0" or evidence != "000000":
            return False
    return True


def validate_endpoint_resolved(output: str) -> bool:
    """ADR-0144: the test requester was resolved from a specific IVRS
    claim exactly once, to the detected unit, before the proof touched
    the unit's registers."""
    lines = output.splitlines()
    resolved = [index for index, line in enumerate(lines) if line.startswith(ENDPOINT_RESOLVED)]
    registers = [index for index, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    return (
        len(resolved) == 1
        and ENDPOINT_RESOLVED_FIELDS.fullmatch(lines[resolved[0]]) is not None
        and len(registers) >= 1
        and resolved[0] < registers[0]
    )


PCI_SAFE = "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0"
FRAMES_RELEASED = "WOLFOS_QEMU_AMDVI_FRAMES_OK released=13 pmm_restored=1"
SHUTDOWN_VERIFIED = "WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED base=0xfed80000 tokens_revoked=1 live_frames=0"
STALE_HAZARD = "WOLFOS_QEMU_AMDVI_STALE_HAZARD leaf_cleared=1 invalidated=0 stale_read_used=1 stale_write_used=1"
STALE_REJECT = ("WOLFOS_QEMU_AMDVI_STALE_REJECT invalidated=1 completion_wait=1 observer_written=1 "
                "stale_read_denied=1 stale_write_denied=1 source_intact=1")
DOMAIN_PUBLISHED = "WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=publish domain=1 sealed=1 recorded=1"
DOMAIN_REVOKED = "WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=revoke domain=1 sealed=1 recorded=1"
DOMAIN_LEDGER = ("WOLFOS_QEMU_AMDVI_DOMAIN_LEDGER endpoint=ivrs domain=1 published=1 revoked=1 "
                 "policy_denies_revoked=1")
DOMAIN_PREFIXES = ("WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED ", "WOLFOS_QEMU_AMDVI_DOMAIN_LEDGER ")


def validate_domain_ledger(output: str) -> bool:
    """ADR-0152: the revoked mapping was published and revoked through a
    DmaDomain ledger, each completed by exactly one sealed AMD-Vi domain
    invalidation, in order: publish, stale hazard, revoke, ledger summary,
    stale rejection."""
    lines = output.splitlines()
    domain_lines = [line for line in lines if line.startswith(DOMAIN_PREFIXES)]
    if domain_lines != [DOMAIN_PUBLISHED, DOMAIN_REVOKED, DOMAIN_LEDGER]:
        return False
    if lines.count(STALE_HAZARD) != 1 or lines.count(STALE_REJECT) != 1:
        return False
    order = [lines.index(line) for line in
             (DOMAIN_PUBLISHED, STALE_HAZARD, DOMAIN_REVOKED, DOMAIN_LEDGER, STALE_REJECT)]
    return order == sorted(order)


DOMAIN_DETACHED = ("WOLFOS_QEMU_AMDVI_DOMAIN_DETACHED domain=1 unit=0xfed80000 dte_blocked=1 "
                   "invalidate_devtab=1 invalidate_pages=1 completion_wait=1 sealed=1 "
                   "table_still_maps_observer=1 observer_write_denied=1 bus_master=0")
DOMAIN_RETIRED = ("WOLFOS_QEMU_AMDVI_DOMAIN_RETIRED domain=1 outstanding=0 released=1 "
                  "released_only_after_detach=1 reused=1")
EVENT_LOG_PREFIX = "WOLFOS_QEMU_AMDVI_EVENT_LOG "
DEFAULT_DENY = ("WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=256 blocked=255 installed=1 "
                "untranslated=0")
AUTHORIZED_DMA_PREFIX = "WOLFOS_QEMU_AMDVI_AUTHORIZED_DMA_OK "


def validate_default_deny(output: str) -> bool:
    """ADR-0175: before the first authorized DMA, the device table held
    the blocking entry for every covered device id except the EDU's
    translation, so nothing else on the unit is passed through."""
    lines = output.splitlines()
    if sum(line.startswith("WOLFOS_QEMU_AMDVI_DEFAULT_DENY ") for line in lines) != 1:
        return False
    if lines.count(DEFAULT_DENY) != 1:
        return False
    dma = [index for index, line in enumerate(lines) if line.startswith(AUTHORIZED_DMA_PREFIX)]
    return len(dma) >= 1 and lines.index(DEFAULT_DENY) < dma[0]


IVRS_SPECIAL_PREFIX = "WOLFOS_ACPI_IVRS_SPECIAL "
# QEMU 8.2.2 build_amd_iommu with intremap=on lists the southbridge
# I/O APIC (MADT ID 0) at 00:14.0 and no HPET.
IVRS_SPECIAL = ("WOLFOS_ACPI_IVRS_SPECIAL index=0 variety=ioapic handle=0 device=0000:00:14.0 "
                "unit=0xfed80000 intremap=0")
IOAPIC_SOURCES_PREFIX = "WOLFOS_ACPI_IVRS_IOAPIC_SOURCES "
IOAPIC_SOURCES = ("WOLFOS_ACPI_IVRS_IOAPIC_SOURCES status=complete ioapics=1 tied=1 hpets=0 "
                  "intremap=0")


def validate_ioapic_sources(output: str) -> bool:
    """ADR-0176: the IVRS special entry for the one I/O APIC was read and
    tied to the MADT's I/O APIC before the proof touched the unit, with
    interrupt remapping still off and no special-entry error."""
    lines = output.splitlines()
    specials = [index for index, line in enumerate(lines) if line.startswith(IVRS_SPECIAL_PREFIX)]
    sources = [index for index, line in enumerate(lines) if line.startswith(IOAPIC_SOURCES_PREFIX)]
    registers = [index for index, line in enumerate(lines) if line.startswith(SMOKE_REGISTERS)]
    return (
        len(specials) == 1
        and lines[specials[0]] == IVRS_SPECIAL
        and len(sources) == 1
        and lines[sources[0]] == IOAPIC_SOURCES
        and len(registers) >= 1
        and specials[0] < sources[0] < registers[0]
        and "WOLFOS_ACPI_IVRS_SPECIAL_ERROR" not in output
    )


# ADR-0179: before the unit is enabled, every covered entry but the
# southbridge I/O APIC's (00:14.0, devid 0xa0) points at one shared
# table of 512 zero IRTEs, the EDU's included.
INTERRUPT_DEFAULT_BLOCK = re.compile(
    r"WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=(0x[0-9a-f]*[1-9a-f][0-9a-f]*000) "
    r"len_field=9 entries=512 zeroed=1 covered=256 blocking=255 own=0 untranslated=1 "
    r"edu_on_blocking=1 before_enable=1"
)
INTERRUPT_EXEMPT = "WOLFOS_QEMU_AMDVI_INTERRUPT_EXEMPT device_id=0xa0 source=ivrs_ioapic iv=0"
RING_PREFIX = "WOLFOS_QEMU_AMDVI_RING "


def _blocking_table(output: str) -> str | None:
    """ADR-0179: the one default-block line, after the default-deny audit
    and before the rings are published, followed by exactly one exempt
    I/O APIC line; returns the blocking table's address."""
    lines = output.splitlines()
    block = [index for index, line in enumerate(lines)
             if line.startswith("WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK ")]
    exempt = [index for index, line in enumerate(lines)
              if line.startswith("WOLFOS_QEMU_AMDVI_INTERRUPT_EXEMPT ")]
    ring = [index for index, line in enumerate(lines) if line.startswith(RING_PREFIX)]
    if len(block) != 1 or len(exempt) != 1 or not ring or DEFAULT_DENY not in lines:
        return None
    fields = INTERRUPT_DEFAULT_BLOCK.fullmatch(lines[block[0]])
    if fields is None or lines[exempt[0]] != INTERRUPT_EXEMPT:
        return None
    if not lines.index(DEFAULT_DENY) < block[0] < exempt[0] < ring[0]:
        return None
    return fields.group(1)


# ADR-0178/0179: the EDU MSI dropped by the default blocking table,
# remapped through IRTE 0x62 of its own 256-entry table, then blocked
# once that IRTE is invalid. QEMU's BSP has xAPIC id 0; the IRTE is
# valid | vector 0x61 << 16.
MSI_DEFAULT_BLOCKED = re.compile(
    r"WOLFOS_QEMU_AMDVI_MSI_DEFAULT_BLOCKED iv=1 intctl=remap table=(0x[0-9a-f]+) len_field=9 "
    r"msi_addr=0xfee00000 msi_data=0x61 irte=0x0 irr=0 delivered=0"
)
MSI_REMAPPED = re.compile(
    r"WOLFOS_QEMU_AMDVI_MSI_REMAPPED iv=1 intctl=remap table=(0x[0-9a-f]*[1-9a-f][0-9a-f]*000) "
    r"len_field=8 index=0x62 irte=0x610001 msi_addr=0xfee00000 msi_data=0x62 vector=0x61 "
    r"apic_id=0 delivered=1 completion_wait=1"
)
MSI_BLOCKED = ("WOLFOS_QEMU_AMDVI_MSI_BLOCKED index=0x62 irte=0x0 completion_wait=1 irr=0 "
               "delivered=0 total_delivered=1")
MSI_RESTORED = re.compile(
    r"WOLFOS_QEMU_AMDVI_MSI_RESTORED msi=0 bme=0 dte_interrupt_table=blocking irte=0 "
    r"audit_blocking=255 audit_own=0 audit_untranslated=1 "
    r"svr_saved=(0x[0-9a-f]+) svr_restored=(0x[0-9a-f]+) pic_restored=1 lapic_unmapped=1"
)
MSI_PREFIXES = ("WOLFOS_QEMU_AMDVI_MSI_", )
SUBMIT_PREFIX = "WOLFOS_QEMU_AMDVI_SUBMIT command="


def _submitted(lines: list[str], start: int, end: int) -> list[str]:
    return [line[len(SUBMIT_PREFIX):].split(" ", 1)[0]
            for line in lines[start + 1:end] if line.startswith(SUBMIT_PREFIX)]


def validate_msi_remapping(output: str) -> bool:
    """ADR-0178/0179: after the event-log check and before the detach,
    the EDU MSI was dropped by the default blocking table, was
    delivered through a valid IRTE of its own table only after the DTE
    and that table were invalidated with completion waits, was blocked
    after the IRTE was made invalid and the table invalidated again,
    and everything the stage changed was restored, the EDU back on the
    blocking table."""
    blocking_table = _blocking_table(output)
    if blocking_table is None:
        return False
    lines = output.splitlines()
    stage = [index for index, line in enumerate(lines) if line.startswith(MSI_PREFIXES)]
    if len(stage) != 4:
        return False
    default_blocked, remapped, blocked, restored = stage
    default_fields = MSI_DEFAULT_BLOCKED.fullmatch(lines[default_blocked])
    remapped_fields = MSI_REMAPPED.fullmatch(lines[remapped])
    restored_fields = MSI_RESTORED.fullmatch(lines[restored])
    if (default_fields is None
            or default_fields.group(1) != blocking_table
            or remapped_fields is None
            or remapped_fields.group(1) == blocking_table
            or lines[blocked] != MSI_BLOCKED
            or restored_fields is None
            or restored_fields.group(1) != restored_fields.group(2)):
        return False
    event_log = [index for index, line in enumerate(lines) if line.startswith(EVENT_LOG_PREFIX)]
    if DOMAIN_DETACHED not in lines or len(event_log) != 1:
        return False
    if not event_log[0] < default_blocked < remapped < blocked < restored < lines.index(DOMAIN_DETACHED):
        return False
    return (
        _submitted(lines, default_blocked, remapped)
        == ["invalidate_device_table", "invalidate_interrupt_table"]
        and _submitted(lines, remapped, blocked) == ["invalidate_interrupt_table"]
        and _submitted(lines, blocked, restored)
        == ["invalidate_device_table", "invalidate_interrupt_table"]
    )


# ADR-0188: COM1's ISA IRQ 4 reaches pin 4 of QEMU's one I/O APIC (id 0,
# 0xfec00000, GSI base 0, 24 pins, all masked); its requester id 0xa0 gets
# its own 256-entry table with IRTE 4 = vector 0x61, the pin's entry names
# index 4 in its vector field, the UART interrupt is delivered once on 0x61,
# then blocked once IRTE 4 is invalid, and the entry and IV=0 are restored.
IOAPIC_ROUTE = re.compile(
    r"WOLFOS_QEMU_AMDVI_IOAPIC_ROUTE isa_irq=4 gsi=4 flags=0x0 ioapic_id=0 base=0xfec00000 "
    r"gsi_base=0 pin=4 entries=24 device_id=0xa0 active_low=0 level=0 pins_masked=24 "
    r"rte_saved=(0x[0-9a-f]+)"
)
IOAPIC_REMAPPED = re.compile(
    r"WOLFOS_QEMU_AMDVI_IOAPIC_REMAPPED iv=1 intctl=remap table=(0x[0-9a-f]*[1-9a-f][0-9a-f]*000) "
    r"len_field=8 pin=4 index=0x4 irte=0x610001 rte=0x4 msi_data=0x4 vector=0x61 apic_id=0 "
    r"delivered=1 completion_wait=1"
)
IOAPIC_BLOCKED = ("WOLFOS_QEMU_AMDVI_IOAPIC_BLOCKED pin=4 index=0x4 irte=0x0 completion_wait=1 "
                  "irr=0 delivered=0 total_delivered=1")
IOAPIC_RESTORED = re.compile(
    r"WOLFOS_QEMU_AMDVI_IOAPIC_RESTORED rte=(0x[0-9a-f]+) pins_masked=24 uart_ier=0 "
    r"dte_interrupt_table=untranslated irte=0 audit_blocking=255 audit_own=0 "
    r"audit_untranslated=1 svr_restored=1 pic_restored=1 lapic_unmapped=1 ioapic_unmapped=1"
)
IOAPIC_PREFIX = "WOLFOS_QEMU_AMDVI_IOAPIC_"
IOAPIC_RTE_MASKED = 1 << 16


def validate_ioapic_remapping(output: str) -> bool:
    """ADR-0188: after the EDU MSI stage was restored and before the
    detach, the I/O APIC's interrupt was delivered through a valid IRTE
    of its requester id's own table only after the DTE and that table
    were invalidated with completion waits, was blocked after the IRTE
    was made invalid and the table invalidated again, and the pin's
    masked entry, the UART and the exempt IV=0 entry were restored."""
    blocking_table = _blocking_table(output)
    if blocking_table is None:
        return False
    lines = output.splitlines()
    stage = [index for index, line in enumerate(lines) if line.startswith(IOAPIC_PREFIX)]
    if len(stage) != 4:
        return False
    route, remapped, blocked, restored = stage
    route_fields = IOAPIC_ROUTE.fullmatch(lines[route])
    remapped_fields = IOAPIC_REMAPPED.fullmatch(lines[remapped])
    restored_fields = IOAPIC_RESTORED.fullmatch(lines[restored])
    msi_remapped = [MSI_REMAPPED.fullmatch(line) for line in lines]
    msi_tables = {match.group(1) for match in msi_remapped if match}
    if (route_fields is None
            or not int(route_fields.group(1), 16) & IOAPIC_RTE_MASKED
            or remapped_fields is None
            or remapped_fields.group(1) == blocking_table
            or remapped_fields.group(1) in msi_tables
            or lines[blocked] != IOAPIC_BLOCKED
            or restored_fields is None
            or restored_fields.group(1) != route_fields.group(1)):
        return False
    msi_restored = [index for index, line in enumerate(lines) if MSI_RESTORED.fullmatch(line)]
    if DOMAIN_DETACHED not in lines or len(msi_restored) != 1:
        return False
    if not msi_restored[0] < route < remapped < blocked < restored < lines.index(DOMAIN_DETACHED):
        return False
    return (
        _submitted(lines, route, remapped)
        == ["invalidate_device_table", "invalidate_interrupt_table"]
        and _submitted(lines, remapped, blocked) == ["invalidate_interrupt_table"]
        and _submitted(lines, blocked, restored)
        == ["invalidate_device_table", "invalidate_interrupt_table"]
        and _submitted(lines, msi_restored[0], route) == []
    )


def validate_domain_release(output: str) -> bool:
    """ADR-0156: after the stale rejection and the event-log check, the EDU
    was detached with sealed evidence, a write to the observer IOVA the
    tables still map was denied, and only then was the domain id returned
    and reused, all before the unit's shutdown proof."""
    lines = output.splitlines()
    if lines.count(DOMAIN_DETACHED) != 1 or lines.count(DOMAIN_RETIRED) != 1:
        return False
    for prefix in ("WOLFOS_QEMU_AMDVI_DOMAIN_DETACHED ", "WOLFOS_QEMU_AMDVI_DOMAIN_RETIRED ",
                   EVENT_LOG_PREFIX, STALE_REJECT, SHUTDOWN_VERIFIED):
        if sum(line.startswith(prefix) for line in lines) != 1:
            return False
    event_log = next(index for index, line in enumerate(lines) if line.startswith(EVENT_LOG_PREFIX))
    order = [lines.index(STALE_REJECT), event_log, lines.index(DOMAIN_DETACHED),
             lines.index(DOMAIN_RETIRED), lines.index(SHUTDOWN_VERIFIED)]
    return order == sorted(order)


FAULT_DRAIN = re.compile(
    r"WOLFOS_QEMU_AMDVI_FAULT_DRAIN bound=1 faults=(\d+) other=0 overflowed=0 truncated=0"
    r" head=0x([0-9a-f]+)"
)


def validate_fault_drain(output: str) -> bool:
    """ADR-0181: after the stale rejection the event log was drained once
    through the production producer, bound to the owned unit's published
    log, with nothing but ordinary DMA faults, no overflow, and the head
    written back just past every drained record. QEMU 8.2.2 logs no fault
    for a cleared leaf, so faults=0 head=0x0 is the expected run; any
    count is accepted only with a head that matches it."""
    lines = output.splitlines()
    drains = [index for index, line in enumerate(lines)
              if line.startswith("WOLFOS_QEMU_AMDVI_FAULT_DRAIN ")]
    event_log = [index for index, line in enumerate(lines) if line.startswith(EVENT_LOG_PREFIX)]
    if len(drains) != 1 or len(event_log) != 1 or STALE_REJECT not in lines:
        return False
    match = FAULT_DRAIN.fullmatch(lines[drains[0]])
    if match is None:
        return False
    faults, head = int(match.group(1)), int(match.group(2), 16)
    if faults > 255 or head != faults * 16:
        return False
    return lines.index(STALE_REJECT) < drains[0] < event_log[0]


REQUIRED_PREFIXES = (
    "WOLFOS_QEMU_AMDVI_REGS ",
    "WOLFOS_QEMU_AMDVI_AUTHORIZED_DMA_OK ",
    "WOLFOS_QEMU_AMDVI_EVENT_LOG ",
    "WOLFOS_QEMU_AMDVI_REVOKE_OK ",
    "WOLFOS_ACPI_IVRS_OK ",
)
QEMU_AMD_IOMMU_PROPERTY = re.compile(r"^\s*(?:amd-iommu\.)?([a-z][a-z0-9-]*)\s*=")


def get_qemu_amd_iommu_props() -> list[str]:
    """Query QEMU for supported amd-iommu device properties."""
    try:
        result = subprocess.run(
            ["qemu-system-x86_64", "-device", "amd-iommu,help"],
            capture_output=True, text=True, timeout=10, check=True,
        )
        return list(dict.fromkeys(
            match[1] for line in result.stdout.splitlines()
            if (match := QEMU_AMD_IOMMU_PROPERTY.match(line))
        ))
    except (FileNotFoundError, subprocess.SubprocessError):
        return []


def get_qemu_version() -> str:
    """Get QEMU version string."""
    try:
        result = subprocess.run(
            ["qemu-system-x86_64", "--version"],
            capture_output=True, text=True, timeout=5, check=False,
        )
        return result.stdout.strip().splitlines()[0] if result.stdout else "unknown"
    except (FileNotFoundError, subprocess.TimeoutExpired):
        return "unknown"


ISA_DEBUG_EXIT_SUCCESS = 33


def build_amd_iommu_device_args(props: list[str]) -> list[str]:
    """Build -device amd-iommu arguments using supported properties."""
    # Preferred properties in order of preference
    preferred = ["dma-remap", "intremap", "iommu-platform"]
    args = []
    for prop in preferred:
        if prop in props:
            args.append(f"{prop}=on")
    if not args:
        # Fallback: try without properties if none recognized
        return ["amd-iommu"]
    # Single argument: "amd-iommu,prop1=on,prop2=on" (not split across multiple -device args)
    return [f"amd-iommu,{','.join(args)}"]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    parser.add_argument("--serial-log", type=Path)
    args = parser.parse_args(argv)
    if not args.iso.is_file():
        parser.error(f"ISO is not a file: {args.iso}")
    if args.serial_log and args.serial_log.exists() and args.iso.samefile(args.serial_log):
        parser.error("serial log and ISO must be different files")

    qemu_version = get_qemu_version()
    print(f"QEMU version: {qemu_version}")

    amd_iommu_props = get_qemu_amd_iommu_props()
    print(f"AMD IOMMU properties: {amd_iommu_props}")

    amd_iommu_args = build_amd_iommu_device_args(amd_iommu_props)
    print(f"Using AMD IOMMU args: {amd_iommu_args}")

    with tempfile.TemporaryDirectory(prefix="wolfos-amdvi-") as directory:
        serial_log = args.serial_log or Path(directory) / "serial.log"
        serial_log.write_bytes(b"")
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults",
            "-m", "512M", "-smp", "1",
            "-vga", "std",
        ]
        command.extend(["-device"] + amd_iommu_args)
        command.extend([
            "-device", "edu",
            "-cdrom", str(args.iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ])
        try:
            result = subprocess.run(
                command, capture_output=True, timeout=90, check=False, text=True,
            )
        except (FileNotFoundError, subprocess.TimeoutExpired) as error:
            print(f"FAIL: QEMU AMD-Vi probe: {error}")
            print(serial_log.read_text(errors="replace"))
            if isinstance(error, subprocess.TimeoutExpired) and error.stderr:
                # TimeoutExpired carries bytes even when the run uses text mode.
                print(error.stderr.decode(errors="replace"), file=sys.stderr)
            return 1

        output = serial_log.read_text(errors="replace") if serial_log.exists() else ""
        print(output)
        if (
            SUCCESS not in output
            or not validate_detection(output)
            or not validate_endpoint_resolved(output)
            or not validate_isolation_map(output)
            or not validate_dma_readiness(output)
            or any(marker not in output for marker in REQUIRED_PREFIXES)
            or STALE_HAZARD not in output
            or STALE_REJECT not in output
            or not validate_domain_ledger(output)
            or not validate_domain_release(output)
            or not validate_default_deny(output)
            or not validate_ioapic_sources(output)
            or not validate_msi_remapping(output)
            or not validate_ioapic_remapping(output)
            or not validate_fault_drain(output)
            or FAIL_CLOSED_POLICY not in output
            or PCI_SAFE not in output
            or FRAMES_RELEASED not in output
            or not shutdown_precedes_release(output)
            or "WOLFOS_QEMU_AMDVI_FAIL" in output
            or "WOLFOS_QEMU_AMDVI_EVENT_OTHER" in output
            or result.returncode != ISA_DEBUG_EXIT_SUCCESS
        ):
            print(f"FAIL: no complete AMD-Vi DMA revocation proof; exit={result.returncode}")
            print(result.stderr, file=sys.stderr, end="")
            return 1

    print("PASS: AMD-Vi translated an authorized EDU DMA, a cleared leaf alone left a usable "
          "stale translation, and after a sealed domain invalidation and completion wait the "
          "IOMMU denied the same stale read and write; the DmaDomain ledger published and "
          "revoked the mapping only with that evidence; every device but the I/O APIC had "
          "its MSIs on an all-invalid table before the unit was enabled, the EDU MSI was "
          "dropped by it, was delivered through a valid IRTE and was blocked once that IRTE was invalid; "
          "the I/O APIC's COM1 interrupt was delivered only through its own table's valid IRTE "
          "and blocked once that IRTE was invalid, its masked entry and IV=0 restored; "
          "the EDU was then detached with sealed "
          "evidence, a write to a still-mapped IOVA was denied, and only then was the domain id "
          "released and reused; registers, bus mastering and PMM frames were restored.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
