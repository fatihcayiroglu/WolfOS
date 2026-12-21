# ADR-0326: Live bootstrap PMM bitmap reconciliation

## Context

ADR-0325 left eight visible warnings in the default kernel. Most stem
from smoke-only data-path helpers or constants with independent copies.
In addition, the boot PMM summary only reported bookkeeping counters:
an incorrect bitmap population, cleared metadata bit or marked tail bit
could contradict those counters without a final independent scan.

## Decision

- Validate the physical endpoints of the selected metadata frame range
  against the original memory-map plan before writing the bitmap.
- Read initial PMM statistics through its existing synchronized interface
  after successful initialization rather than returning a second copy
  from initialization.
- Before ordinary boot success, scan the allocated bitmap under the
  existing PMM lock and reconcile actual marked bits with metadata plus
  allocated-frame counts. Check extent, nonempty contiguous metadata
  reservation, last-byte padding and every metadata bit. Fail closed on
  disagreement. No frame allocation, free or bitmap modification occurs
  in this check; it scans only one bit of metadata per managed frame.
- Independently validate exact ordered initial/late PMM records on real
  ordinary, four-vCPU, 65-GiB and serial-shell QEMU boots. Require
  matching layout and conservation, test missing/duplicate/forged records,
  and retain the existing high-frame proof.
- Derive APIC mapping bounds from the actual layout constants; check
  register width, alignment and containment at compilation. Use raw
  pointers to real byte-array fields in existing aligned stack wrappers,
  without changing assembly, stack sizes, scheduling or ownership.
  Restrict framebuffer proof/editor methods and COM1 receive to their
  actual features and tests.
- Expand the comparison from 23 to 27 configurations (high memory,
  framebuffer console, APIC preemption and PIT timer included).
  No new lint suppression and no test disabled.

## Limits

The bitmap scan is an O(bitmap bytes) one-time boot check, not a diagnostic
of every physical RAM page or a proof of all frame ownership relations.
It cannot detect a corruption that changes two bits while keeping the
population correct unless metadata or padding is affected. No physical
hardware timing or boot-latency measurement yet. Smoke flavors exiting
before ordinary boot success keep their existing proof contracts.
The driver resource enum remains available for staged ownership and
admission contracts; do not fabricate active resource claims just to
remove its inherited warning. Feature-specific and suppressed warning
debt remains separate from the visible default diagnostic count.

Require full exact-head P0 and the expanded compiler audit before merge.
