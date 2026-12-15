# ADR-0173: VT-d detach invalidates only the detached device's context cache

Status: Proposed (draft PR, stacked on ADR-0172)

## Context

Both VT-d detach producers (the register path of ADR-0156 and the
queued path of ADR-0165) cleared the device's context entry and then
invalidated the whole context cache. That is correct but drops every
other device's cached context on the unit: with many devices, each
detach makes all of them walk the root and context tables again.

## Decision

1. Register path: after clearing the entry, `detach_vtd_domain` writes
   CCMD with ICC (63), CIRG device-selective 11b (62:61), the device's
   source id at 31:16, function mask 0 at 33:32 and the domain id at
   15:0 (`vtd_ccmd_device`). On completion CAIG (60:59) must be
   non-zero: device (11b), domain (10b) or global (01b) all cover the
   entry; 00b (nothing invalidated) still refuses, leaving the device
   blocked and the id leased.
2. Queued path: `detach_vtd_domain_queued` submits a device-selective
   context-cache descriptor (type 1, granularity 11b at 5:4, domain id
   at 31:16, source id at 47:32, function mask 0 at 49:48;
   `vtd_cc_device`) instead of the global one. Domain id 0 is refused.
3. `VtdDomainDetached::context_cache` records the granularity: CAIG for
   the register path, the submitted descriptor's for the queued one.
   The VT-d QEMU smoke prints it on both detach lines
   (`context_cache=device` under QEMU), and the checker requires that
   value.
4. Attach keeps its global context-cache invalidation.

Encodings were cross-checked in the project reference set (QEMU 8.2.2
`intel_iommu_internal.h` and `intel_iommu.c`, Linux v6.12
`intel-iommu.h`, FreeBSD 14.1 `intel_reg.h`), not inferred from
capability values. QEMU's `vtd_context_cache_invalidate` answers a
device request with `VTD_CCMD_DEVICE_INVL_A`.

## Evidence

- Host tests: 297 pass (2 new). Literal CCMD value and descriptor for
  fixed devices and ids; field extraction as QEMU does it and
  composition as Linux and FreeBSD do; CAIG decoding for all four
  values; the register detach writes the device command and reports
  device, domain or global as CAIG says, and refuses 00b; the queued
  detach submits the device descriptor.
- Mutations: 17 of 17 caught.
- `make test` passes; checker tests require `context_cache=device` on
  both detach lines. Kernel warnings unchanged.
- QEMU: CI only (no local QEMU here). Emulator evidence, not physical
  hardware.

## Limits

- Function-mask (multi-function) invalidation is not used; each
  detach names one function.
- Physical hardware may widen the request; the evidence then says so.
