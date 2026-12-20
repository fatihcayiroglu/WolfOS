# ADR-0312: Host bridge apertures from `_CRS` bound resource assignment

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0311 places a hot-added function's BARs inside the windows its port
forwards. Those windows were programmed by firmware into the bridge. The
kernel trusted them without asking whether the host bridge above
forwards those addresses at all. A window outside the host bridge's
apertures decodes nothing, or worse, overlaps RAM or another device's
registers.

The PCI host bridge's `_CRS` in the DSDT declares what the bridge
forwards. The kernel already reads it for the bus range (ADR-0300).

The descriptors follow ACPICA's `amlresrc.h` and `acrestyp.h`
(`refs/linux-v6.12`):

- **Address space descriptors.** Word (0x88), DWord (0x87) and QWord
  (0x8a). Each holds a resource type (0 memory, 1 I/O, 2 bus number),
  general flags (bit 0 set means the bridge consumes the range rather
  than produces it), then granularity, minimum, maximum, translation
  offset and length.
- **QEMU v8.2.2's q35 `PCI0._CRS`** (`refs/qemu-v8.2.2/acpi-build.c`,
  `build_crs`) produces:
  - the bus range;
  - the configuration ports as a consumed I/O descriptor;
  - two I/O ranges;
  - the VGA hole;
  - the 32-bit PCI hole and the 64-bit PCI hole.

## Decision

- `aml::apertures(template)` returns every produced memory and I/O
  range, up to eight. It returns none at all, so nothing is trusted, if
  any of these holds:
  - the template is malformed or has no end tag;
  - a produced range has min above max;
  - a length is not `max - min + 1`;
  - a translation offset is nonzero (CPU and bus addresses would
    differ);
  - an extended address space descriptor appears;
  - there are more than eight produced ranges.

  Consumed ranges and the bus range are skipped.
- `pci_osc::HostBridge` and `BridgeOutcome` carry the apertures of a
  bridge whose `_CRS` is one readable name.
- `pci_osc::apertures_covering` follows the same rule as
  `grant_covering`: the one known host bridge whose range holds the bus,
  or none.
- Every boot prints `WOLFOS_ACPI_HOST_APERTURES` for each host bridge.
  For every bridge on segment 0 it also prints `WOLFOS_PCIE_WINDOWS`:
  whether each of its memory, prefetchable and I/O windows is `inside`
  an aperture, `outside`, `closed`, or `unknown`. Reads only.
- ADR-0311's assignment now refuses unless every open window of the
  port lies inside an aperture of the right kind. It refuses with
  `NoHostApertures` when the apertures are not certain, and with
  `WindowOutsideHostBridge` otherwise. Once placed, the BAR must lie
  inside one memory aperture, which `WOLFOS_PCIE_RESOURCES` names.

## Consequences

- Resource assignment no longer rests on bridge programming alone. A
  window the firmware's own description does not back is refused, fail
  closed.
- **Not yet:**
  - Apertures in an SSDT are not read.
  - A `_CRS` that is a method is not evaluated.
  - Translation offsets, used by some non-x86 hosts, are refused rather
    than applied.
  - A bridge window that is outside is reported, not changed.
- **Evidence:**
  - Host tests:
    - `aml::apertures` against a q35-shaped template, consumed ranges,
      and every refusal case;
    - `pci_osc::apertures_covering`;
    - the hot-plug smoke validator, which checks:
      - that the aperture line exists;
      - that both root ports' memory windows are inside;
      - that the BAR lies in a declared memory aperture.
  - QEMU: the `pcie-hotplug-smoke` CI step and every other boot's new
    lines.
  - Physical hardware: none.
