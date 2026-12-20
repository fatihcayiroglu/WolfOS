# ADR-0321: Read-only inventory of nonzero PCI segments

## Decision

The firmware MCFG parser identifies valid, non-overlapping ECAM allocations.
The existing ACPI ownership guard must approve them before this inventory
can read anything. The existing guarded ECAM page window supplies the reads,
with supervisor-only, uncached, read-only, NX mapping and checked rollback.
Segment 0 retains its existing legacy path: the new scan never uses legacy
configuration ports. Each emitted record preserves segment, bus, device and
function, identifies the device, records the class/revision and header,
and reports the observed bus-master bit (not an authorisation).

Enumeration walks conventional function zero and uses its multifunction
bit to scan functions 1–7, including holes. Each present function is read
within one mapping and an identity reread must agree. An inaccessible
mapping, inconsistent snapshot or exhausted budget ends the scan explicitly
incomplete. A rollback failure stops boot. At most 65,536 function pages
are probed and 64 identity records are logged; both the total and logged
counts are reported. Region completion does not assert ARI coverage,
bridge reachability, device liveness, or safe removal.

## Security boundary

This is inventory, not resource or driver admission. Nonzero segments
have no new DMA authorisation, IOMMU programming, BAR writes, hot-plug
control, or legacy fallback. The existing segment-zero isolation map and
hot-plug path are unchanged; neither may consume the new inventory as
ownership evidence.

## Acceptance

Host cases cover segment separation, disjoint ranges including bus 255,
multifunction holes, segment-zero exclusion, mapping refusal, budget
exhaustion and inconsistent snapshots. Existing QEMU P0 runs must remain
green. Both existing PCIe ACS QEMU fixtures now require the zero-nonzero-region
marker and no nonzero-function or refusal records. This cannot prove
real nonzero-segment hardware discovery. Physical hardware
and positive nonzero-segment ECAM evidence remain outstanding until
actually demonstrated. Warning comparisons must use the same feature and
toolchain as main.
