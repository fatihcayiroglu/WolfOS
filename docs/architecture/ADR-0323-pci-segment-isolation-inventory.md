# ADR-0323: Segment-aware boot DMA isolation inventory

The conventional nonzero-segment ECAM inventory (ADR-0321) is useful
only if its full location survives the firmware and IOMMU lookup.
Previously the isolation map always queried segment zero and used two
parser traversals per device. This change resolves the claim and group
together using the complete segment/BDF and validates the winning unit's
alignment and segment. An unavailable selected firmware table or a
malformed/ambiguous resolution is refused, never silently unclaimed.
Live observations are looked up by exact segment and physical unit base.

## Boot integration

Preserve the original segment-zero record/summary contract. Defer the
already ownership-approved nonzero ECAM scan until read-only IOMMU
detection is complete; stream each full location after its temporary
config mapping is removed. There is no second scan and no persistent BDF
array. Apply the same diagnostic classifier and tally to these locations
and emit separate full-segment records and a summary.

ACPI group resolution is bounded to 512 nonzero functions independently
of the 65,536 ECAM probe cap and 64-record inventory log cap. All observed
functions are counted; after the classification cap, omitted functions
are counted separately, and the overall map is not described as complete.
Missing or refused MCFG, a read refusal, an exhausted scan budget and an
empty list of nonzero MCFG regions are distinct outcomes in the serial
summary (the ACPI ownership report provides the cause of unavailable ECAM).
A disagreement between inventory and classification counts, rollback
failure or permissive DMA evidence stops boot.

## Safety and evidence

A firmware group's completeness remains a firmware claim only. Neither
an inventory record nor a live snapshot establishes native driver
ownership, safe removal, BAR assignment or DMA authorisation. No new PCI
or IOMMU writes occur. The separate probe-window preflight (ADR-0322)
must also be integrated before this feature is accepted into main.

Host tests exercise DMAR and IVRS claims in distinct segments, catch-all
exclusion, malformed/ambiguous input, exact live lookup and bounded
classification. Both existing PCIe ACS QEMU fixtures require the explicit
zero-nonzero-region isolation summary; they do not prove a positive
nonzero ECAM device or physical hardware. Those remain pending.

The live VT-d evidence decoder now consumes the shared VT-d GSTS
definitions rather than duplicating five status-bit literals. This is
a real runtime use of existing staged definitions, not lint suppression;
the compiler-warning delta still requires the exact-head audit.

## Shared resolver integration

The shared translated-endpoint resolvers now retain the firmware group
summary they already computed (completeness and member count). The boot
map consumes that metadata and the resolved full location in one pass,
rather than bypassing the endpoint APIs used by the DMA policy. Synthetic
host endpoint fixtures carry no group completeness. The metadata does not
grant group isolation, DMA, or native binding.
