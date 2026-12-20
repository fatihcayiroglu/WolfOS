# ADR-0316: Host bridges are read from the DSDT and every SSDT as one namespace

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0300 read PCI host bridges from the DSDT alone. Firmware commonly
splits the ACPI namespace across the DSDT and SSDTs:

- Multi-socket and multi-segment servers often declare additional root
  bridges in SSDTs.
- Some firmware adds `_OSC`, `_CRS` or Names to a DSDT bridge with
  `Scope (\_SB.PCI0)` in an SSDT.

`grant_covering` refuses a bus that two known bridges claim. It also
requires every known bridge's range to be known. An SSDT-only bridge was
not known at all, so its buses could be granted under a DSDT bridge
whose range overlapped them. That was a fail-open gap.

## Decision

1. **Find every SSDT.** The boot walk records each SSDT the root table
   lists, up to 16. With more than 16, no bridge's range is known, and
   nothing is granted.
2. **One namespace.** `host_bridges_in` walks the DSDT and every SSDT,
   in root-table order, as one namespace:
   - A bridge is a device with a PCI host bridge `_HID` or `_CID` in any
     block.
   - Its `_SEG`, `_CRS` and `_OSC`, and the Names its `_OSC` may read
     (ADR-0313), are gathered from every block.
   - An object declared under it in two blocks is a duplicate, and the
     bridge is unusable.
3. **Fail closed.** An SSDT that cannot be loaded, has the wrong
   signature, or cannot be walked whole might declare a bridge. Then no
   bridge's range is known, and nothing is granted.
4. **Integer width.** `_OSC` runs with the integer width of the table
   that defines it.
5. **Evidence.** The walk prints `WOLFOS_ACPI_OSC_SSDTS walked=N`.
   Refusals print `status=too_many_ssdts`, `status=ssdt_unreadable`, or
   `status=unreadable ... ssdts=N`.

`_SEG` and `_CRS` methods stay refused: evaluating them is not part of
this ADR.

## Verification

- **Host** (`pci_osc.rs`):
  - A bridge completed in an SSDT gets its range, its `_OSC` with the
    SSDT's width, and Names from both blocks. It is queried and
    committed.
  - A bridge declared only in an SSDT is found.
  - `_OSC` declared again in an SSDT makes the bridge a duplicate.
  - An unwalkable SSDT makes every bridge unusable.
  - An SSDT bridge overlapping the DSDT bridge's buses leaves the
    overlap ungranted.
- **QEMU.** The P0 boots print the SSDT count walked and keep their
  existing grant lines.
- **Physical hardware.** None.
