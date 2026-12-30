# ADR-0603: Telling of the memory firmware reserves for devices' DMA

Status: accepted.

## Context

Intel laptops and desktops nearly always declare two or more VT-d units (one for the
integrated graphics, one for everything else) and reserved memory regions (RMRRs) that
the firmware's own USB keyboard support and the graphics device go on using. WolfOS
gives devices to a unit only on a machine with exactly one unit and no such region
(ADR-0473), so on these machines every device is left alone, correctly. What the log
said was only the count of regions, which is not enough to decide later, from a real
machine's report, which device each region belongs to.

## Decision

- `dmar_reserved` reads each RMRR (VT-d specification 8.4: segment, base, last byte and
  device scopes) from a DMAR that `parse_dmar` has accepted whole.
- The boot logs up to 16 of them as `WOLFOS_ACPI_DMAR_RESERVED index= segment= base= end=
  scopes= first=bus:dev.fn path_length=`.
- Nothing is mapped, and no rule about which machines' devices are used changes.
- The machine matrix gains a QEMU machine with such a DMAR added (two units, regions for
  the USB controller at 00:14.0 and the graphics device at 00:02.0, no unit behind it):
  the desktop starts, says `not_supported` / `several_vtd_units`, tells of both regions
  and touches no controller.

## Evidence

- Host: an RMRR pair with one and two scopes, beside a unit.
- QEMU: the matrix machine above.

## Limits

- Several units, RMRRs and IVMDs still keep devices off. Using them needs evidence from
  real machines first, which these lines are for.
