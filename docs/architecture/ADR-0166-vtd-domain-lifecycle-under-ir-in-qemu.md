# ADR-0166: Run a whole VT-d domain lifecycle with interrupt remapping live, in QEMU

Status: Proposed (draft PR, stacked on ADR-0165)

## Context

ADR-0164 and ADR-0165 gave a unit with queued invalidation (QI) a way to
translate, flush a domain's IOTLB and detach a device, all through the
queue, because QEMU ignores the CCMD and IOTLB registers while QI is on.
They had host tests only. The VT-d QEMU smoke ran its DMA stages with
register invalidation, took the root table down, and only then brought
interrupt remapping (IR) up, so IR and translation never ran together
there. Two gaps also blocked that:

- Nothing could attach a device under QI. The root-table publication
  flushes the context cache through CCMD; an entry installed after IR
  came up had no context-cache flush at all. The smoke boots QEMU with
  `caching-mode=on`, under which a unit may cache not-present entries.
- Nothing could switch translation off under IR. Writing GCMD as 0, as
  the root-only recovery does, also clears QIE and IRE.
- The root shutdown proof required GSTS to show nothing but RTPS. Once
  an IR table pointer was set, IRTPS stays latched (QEMU never clears
  it), so a shutdown after IR could never verify.

## Decision

1. `attach_vtd_domain_queued` installs one device's absent context entry
   for a domain on a unit with IR live (TE on or off). Before any
   register access it refuses: zero budget, a dead owner, an owner or
   accessor not bound to the unit, stale or foreign root or IR tokens,
   tables that are not the token's path for the device's bus, domain 0,
   an invalid second-level root, and a device whose entry is not absent
   (a live entry is detached first, never overwritten). Before writing
   the entry: GSTS exactly RTPS, QIES, IRTPS and IRES (with or without
   TES), RTADDR, IRTA and IQA reading back the tokens, CAP.ND bounding
   the id, FSTS.IQE clear. Then the entry is installed and read back, and
   a global context-cache invalidation is queued and waited for. GSTS
   must read the same afterwards. It returns sealed `VtdDomainAttached`.
2. `disable_vtd_translation_under_ir` is the inverse of
   `enable_vtd_translation_under_ir`: tokens and binding checked before
   access, GSTS must be exactly TES, RTPS, QIES, IRTPS and IRES, one GCMD
   write with TE clear and QIE and IRE kept, TES clear on two polls, and
   the final GSTS exactly RTPS, QIES, IRTPS and IRES.
3. `verify_vtd_unit_shutdown` tolerates IRTPS as it tolerates RTPS, but
   refuses before any access while the owner is still marked IR-live.
   Every other status bit still refuses.
4. The VT-d QEMU smoke now brings IR up after the first domain's
   register detach, while the root table is still live, and runs the
   root shutdown last. Inside the IR stage, after the remapped-MSI proof,
   a new stage takes the id the retired domain released and runs one
   whole lifecycle on the EDU, all through the queue:
   attach (queued context-cache flush), translation on with QIE and IRE
   kept, a mapping published (queued domain IOTLB flush), the authorized
   copy, the mapping revoked (queued flush), the same transfer pair
   retried (the stale read must fault as read-permission at the revoked
   IOVA from the EDU's requester id, the stale write must not land),
   detach (queued context-cache then IOTLB flush), the next read must
   fault as context-not-present, the id released only with that detach
   evidence and leased again, and translation off with IR kept. IR is
   then taken down and the root shutdown verified as before.
5. `scripts/qemu_iommu_smoke.py` requires the eight new lines once each,
   in order, with exact fields, between the MSI proof and the IR
   shutdown, and the root shutdown after the IR negatives.

## Sources

- QEMU v8.2.2 `hw/i386/intel_iommu.c` (project reference set):
  `vtd_handle_gcmd_write` (each GCMD bit handled from `status ^ val`, so
  QIE and IRE must be written as their current levels),
  `vtd_handle_gcmd_te` (TES set and cleared, caches reset),
  `vtd_handle_gcmd_sirtp` (IRTPS set, never cleared), and
  `vtd_handle_ccmd_write` / `vtd_handle_iotlb_write` (ignored while QI is
  on).
- Descriptor encodings are ADR-0164's and ADR-0165's.

## Evidence

- Host tests: 286 pass (7 new). Attach with TE off and on, the queue
  holding CC then wait; a second attach of a live entry refused without
  access; attach, translate, queued detach, attach again; 11 bad inputs
  refused with no register access and the entry absent; 10 unit states
  refused with the entry absent and IQT unmoved; 5 failures after the
  write, leaving the entry for a detach. TE off under IR keeps QIE and
  IRE, IR re-checks live, a second TE-off refuses unwritten; IR down then
  the root shutdown verifies with RTPS and IRTPS; a shutdown while IR is
  live refuses without access; any other bit still refuses. TE-off
  refusals: 4 bad tokens and 2 unbound owners without access, 4 status
  states unwritten, 3 failures after the write.
- Mutations: 22 of 23 caught. Survivor: removing the dead-owner check in
  the attach, which the IR token check repeats.
- Kernel builds: 357 / 288 / 290 / 288 / 326 warnings, all unchanged.
  `make test` passes, including 25 smoke-checker tests (one new, with
  48 refused variants: each line missing, duplicated, swapped with its
  neighbour, and 25 single-field changes).
- QEMU: this PR's CI run of `make qemu-iommu-smoke` is the emulator
  evidence. It is QEMU's VT-d model, not physical hardware.

## Limits

- QEMU resets its caches whenever TE toggles (`vtd_handle_gcmd_te`), and
  the attach runs with TE off, so the run cannot show that the attach's
  context-cache flush was needed. The stale-read and context-not-present
  faults are meaningful because TE stays on from the publish through the
  detach.
- Global context-cache invalidation; device-selective is a refinement.
- One unit, one device, one 4 KiB mapping. No physical-hardware run.
- Production DMA stays denied; nothing here feeds the DMA validators.
