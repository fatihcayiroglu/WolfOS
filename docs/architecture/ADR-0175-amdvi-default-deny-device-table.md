# ADR-0175: AMD-Vi device tables start by blocking every device

Status: Proposed (draft PR, stacked on ADR-0174)

## Context

`AmdViDeviceTable::new` zero-filled its pages. A zeroed device-table
entry has V=0, and QEMU 8.2.2 `amdvi_do_translate` passes a V=0 device
through untranslated with read and write allowed ("devices with V = 0
are not translated"). So once the unit was enabled, every device the
table covered, other than the attached one, could reach all of memory.
ADR-0156 had already chosen V|TV (mode 0, no IR/IW) as the blocking
entry for detach, cross-checked against Linux v6.12 `clear_dte_entry`
and QEMU's walk; it was only used after a detach, never as the default.
VT-d does not have this problem: a zero context entry is not present
and faults.

## Decision

1. `AmdViDeviceTable::new` writes the blocking entry (V=1, TV=1, mode
   0, IR=IW=0, domain 0, words 2 and 3 zero) into every slot it covers
   before returning.
2. `install_translation` takes a slot only if it is exactly the
   blocking entry (it used to require V=0). A detached, blocked slot can
   take a new translation; an installed or foreign one cannot.
3. `default_deny_audit` reads every slot back: each must be exactly the
   blocking entry or exactly an `install_translation` encoding (V, TV,
   mode 4, aligned root inside the width, IR or IW, a 16-bit non-zero
   domain id, words 2 and 3 zero). Anything else, V=0 included, fails.
   `covered_device_ids` reports 128 ids per page.
4. `dma_validator::validate_amdvi` refuses unless the audit passes, so
   evidence for one device also proves no other covered device is
   passed through.
5. The AMD-Vi QEMU smoke prints
   `WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=256 blocked=255 installed=1
   untranslated=0` from the audit before the first DMA, and the checker
   requires exactly that line once, before `AUTHORIZED_DMA_OK`.

## Evidence

- Host tests: 306 pass (1 new; validator test extended). A new table is
  all blocking entries, even over dirty pages; installs, blocks and
  re-installs keep the audit exact; 17 foreign encodings fail the audit
  and refuse an install; the validator refuses with a bystander at V=0
  or any foreign entry, and mints once it is blocked again.
- Mutations: 14 of 14 caught.
- `make test` passes; checker tests require the line, once, before the
  first DMA, with exact values. Kernel and host warnings unchanged.
- QEMU: CI only (no local QEMU here). Emulator evidence, not physical
  hardware.

## Limits

- Interrupts are not covered: the blocking entry still has IV=0, so a
  blocked device's MSIs pass untranslated (ADR-0174). Blocking them
  needs an interrupt table and is the next step.
- Device ids beyond the table are not covered. QEMU does not bound the
  lookup by the table size; real hardware behavior for such ids is not
  verified here. A table covering the whole segment is 512 pages.
- Production DMA stays denied: no production validator caller.
