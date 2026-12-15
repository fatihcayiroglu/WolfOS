# ADR-0176: IVRS special devices tie each I/O APIC to its requester ID

Status: Proposed (draft PR, stacked on ADR-0175)

## Context

ADR-0175 blocks DMA from every device the AMD-Vi device table covers
except a translated one, but a blocked entry still has IV=0, so MSIs
from blocked devices are forwarded untranslated. Blocking them needs an
interrupt remapping table (IV=1, IntCtl remap) for every covered
device. That cannot be done blindly: I/O APICs and HPETs send their
interrupts as requests from a requester ID the IVRS table names in a
special-device entry (type 0x48). A blocking table on that requester ID
would drop the timer and every legacy interrupt. Linux v6.12 refuses to
enable interrupt remapping unless every MADT I/O APIC has such an entry
and one of them is the southbridge I/O APIC at 00:14.0
(`check_ioapic_information`). WolfOS treated 0x48 as an opaque,
completeness-tainting entry (and mislabeled it, with 0x46/0x47, as an
"APM variable-range triple"), and kept no MADT I/O APIC IDs.

## Decision

1. `MadtSummary` keeps the I/O APIC ID (byte 2 of the type-1 entry)
   beside each recorded base; `io_apic_ids()` is `None` when the table
   listed more than `MAX_RECORDED_IO_APICS`.
2. `IvrsHardwareBlock::special_devices` validates the whole entry list
   (the same scan as `contains_device`), stops at End, and reads each
   0x48 entry: handle at byte 4, requester ID at bytes 5..7 (little
   endian), variety at byte 7. Variety 1 is an I/O APIC, 2 an HPET; any
   other refuses (Linux `add_special_device` returns -EINVAL). The same
   (variety, handle) twice, within or across blocks, refuses; so does a
   seventeenth entry.
3. `IvrsSpecialDevices::ioapic_sources` requires every MADT I/O APIC ID
   to have an I/O APIC special entry (an HPET with that handle does not
   count) and one of them to sit at segment 0, 00:14.0. This is stricter
   than Linux, where a later southbridge match sets the result back to
   true after an earlier I/O APIC was missing.
4. The boot walk prints `WOLFOS_ACPI_IVRS_SPECIAL` per special entry and
   one `WOLFOS_ACPI_IVRS_IOAPIC_SOURCES status=complete|incomplete|unknown`
   line after all tables are read (the MADT may come after the IVRS).
   Nothing is remapped (`intremap=0`); a refused list only makes the
   sources unknown, never fails boot.
5. The AMD-Vi smoke checker requires exactly the QEMU line pair
   (`variety=ioapic handle=0 device=0000:00:14.0`, `complete ioapics=1
   tied=1 hpets=0`) before the proof touches the unit, and no
   `WOLFOS_ACPI_IVRS_SPECIAL_ERROR`.

## Evidence

Layouts come only from sources that agree (ADR-0174 rule), all in the
project reference set with SHA-256:

- Linux v6.12 `drivers/iommu/amd/init.c`
  (ceb8c331468c53091a433b32f4da008d4aa6b76262928b0d21d137924b15c8ad):
  `IVHD_DEV_SPECIAL 0x48`, `handle = e->ext & 0xff`,
  `devid = e->ext >> 8`, `type = (e->ext >> 24) & 0xff`,
  `IVHD_SPECIAL_IOAPIC 1`, `IVHD_SPECIAL_HPET 2`,
  `check_ioapic_information`, `IOAPIC_SB_DEVID`.
- Linux v6.12 `include/acpi/actbl2.h`
  (61a442b2a6c44c1b1ae4da90d17de90448a9d2999160713ea8e918c59de76d4a):
  `ACPI_IVRS_TYPE_SPECIAL = 72`, `struct acpi_ivrs_device8c { header;
  u8 handle; u16 used_id; u8 variety; }`, `ACPI_IVHD_IOAPIC 1`,
  `ACPI_IVHD_HPET 2`, and 0x46/0x47 as `EXT_SELECT`/`EXT_START`.
- QEMU 8.2.2 `hw/i386/acpi-build.c`
  (ae4ca7c7601a5e2a9a9a3432f38ea5d4843f593f1c4f747e784a621a13194a28):
  with interrupt remapping supported, `build_amd_iommu` appends
  `(1 << 56) | (IOAPIC_SB_DEVID << 40) | 0x48`, and
  `IOAPIC_SB_DEVID = PCI_BUILD_BDF(0, PCI_DEVFN(0x14, 0))`. A host test
  builds that exact quadword and parses it.
- QEMU 8.2.2 `hw/acpi/acpi-common.c`
  (2451b7f871a5235ee083a126415e43c4271092750790959901b8c86d4859c000):
  `build_ioapic` writes type 1, length 12, the ID at byte 2, and the
  first I/O APIC uses `ACPI_BUILD_IOAPIC_ID` (0).

Host tests: the QEMU entry, padding after End, segment carried through,
unknown varieties, duplicates within and across blocks, the 16-entry
limit, malformed lists, and every `ioapic_sources` outcome. 19 targeted
mutations of the new code are all caught; removing the checker call
fails the checker tests.

## Limits

- QEMU evidence is emulator evidence only, and only once CI prints the
  lines; no physical AMD system has been read.
- Interrupt remapping stays off. This only identifies which requester
  IDs must keep a forwarding remapping table; building those tables,
  blocking tables for other devices, and the interrupt-table
  invalidation are later steps.
- HPET handles are recorded but not tied to an HPET table entry yet.
- Production DMA stays denied.
