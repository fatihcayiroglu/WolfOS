# ADR-0322: Preflight the complete IOMMU probe aperture set

Boot detection previously validated each unit's capabilities after mapping
its registers. The declaration set distinguishes units by segment and
base: the same physical page could be listed for two segments and be
counted twice. Runtime enablement already refuses exact-base aliases,
but detection must not count an aliased or malformed aperture as ready.

Before creating any transient register mapping, validate every selected
firmware unit's **entire mapped page span**. A CPU physical address width
or unit-declared width outside 32–52 bits, zero/unaligned base, overflowing
or out-of-width end, incomplete set, conflicting repeat, or overlap with
any other declared probe span refuses detection wholesale. Segment IDs
do not separate physical addresses. Use one 4-KiB page for VT-d and
three for AMD-Vi, including the page containing AMD-Vi status.
An exact-end boundary is allowed; legitimate adjacent spans do not overlap.

The returned span controls the actual boot mapping. Existing per-unit
RAM and HHDM alias checks, uncached read-only flags, verified unmapping,
capability validation and DMA admission gates remain mandatory.
A refusal is diagnostic, leaves detection unready, and does not enable
translation or native binding. No new production MMIO writes are added.

Host tests cover distinct segments, repeated physical apertures, partially
overlapping AMD-Vi pages, legitimate IVHD repeats, CPU/firmware address
limits, malformed widths/addresses and incomplete or unsupported sets.
The ordinary P0 QEMU scenarios must continue passing; this change does
not prove an actual machine with overlapping firmware apertures.

## Compiler warning audit

The separate compiler-only warning workflow compares exact base/head
commits under the same Rust compiler, target, profile and rustflags.
It checks default and five DMA/PCIe configurations, both ordinary and
with dead_code forced for measurement. The report separates visible
regressions, previously hidden inherited warnings now exposed, newly
detected warnings, and removed warnings. It stores a compact JSON artifact
instead of depending on full P0 logs. It does not replace P0, claim
code-generation/linker warning coverage, or cover the remaining feature
matrix automatically. No suppression is introduced. Run:

```sh
python3 scripts/compiler_warning_audit.py --base main --head HEAD
# Or repeat --configuration FEATURE for specific configurations.
```
