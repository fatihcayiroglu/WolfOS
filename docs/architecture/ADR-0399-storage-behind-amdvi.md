# ADR-0399: NVMe and AHCI behind AMD-Vi

## Context

The NVMe driver core ran behind an Intel VT-d domain (ADR-0200, ADR-0395),
but on AMD-Vi only QEMU's EDU test device had been translated (ADR-0144
onwards). The AMD-Vi lifecycle (device table with default deny and
interrupt blocking, command buffer and event log, sealed base publication,
gated enable, ledgered mappings completed by sealed whole-domain
invalidations, detach, verified shutdown) lived inside the 2050-line EDU
proof, mixed with its MSI and I/O APIC remapping stages. ADR-0394 recorded
the gap.

## Decision

1. **Share, do not copy.** The EDU proof keeps its behavior and its log
   lines; the parts any device needs became `pub(crate)` in
   `amdvi_qemu_smoke.rs`: `prepare_device_table` (one translated DTE read
   back, default-deny audit, every covered entry but the IVRS I/O APIC
   requesters on the zero IRT; the device's name goes into one field of
   its log line), `stop_unit` (CONTROL, running bits, bases, heads and
   tails restored, then the sealed shutdown check), `UnitRegisters` (the
   idle register snapshot), `ioapic_requesters`, `submit_with_completion`
   and `sealed_invalidate`, now generic over the ledger's size. Bus-0
   quiescing moved from the VT-d proof to `pci` for both proofs.
2. **One proof, one driver per flavor, after the EDU proof.**
   `amdvi_driver_proof.rs` is built under the `amdvi_driver_proof` cfg,
   which `build.rs` sets for `nvme-amdvi-smoke` or `ahci-amdvi-smoke`; each
   enables `qemu-amdvi-smoke`, so the EDU proof runs first during ACPI
   discovery, with every check it always had. ACPI discovery also resolves
   the controller through IVRS (a specific claim, the same unit) and
   records it. After the APs park, `amdvi_driver_proof::verify` requires
   the unit idle, claims it again (a verified shutdown released the EDU
   proof's claim) and runs the unchanged driver proof on translated
   addresses through the interface the VT-d proof uses: `nvme_iommu_smoke`
   or `ahci_iommu_smoke`, now built under the `nvme_translated` and
   `ahci_translated` cfgs. Exactly one flavor may be built at a time. The boot quiescing of the AMD-Vi
   flavors also stops the NVMe controller, which firmware leaves mastering
   the bus. The validators share their AMD-Vi checks
   (`scripts/amdvi_driver_proof.py`) and check each driver's own line as
   its VT-d validator does.
3. **Least access, through the ledger only.** Each of the driver's frames
   (eight for NVMe, six for AHCI) is
   mapped at its own I/O virtual address above 256 GiB with its role's
   access. Every mapping reaches the I/O page tables only by applying a
   ledger request, and is recorded only with sealed invalidation evidence
   from the unit: one sealed publish per frame before the controller may
   master the bus, and one sealed revocation per frame, one of them mid-run.
4. **Probes on the live queue.** A read aimed at the physical address of an
   unmapped canary frame, and a read at a buffer just revoked, must leave
   both frames untouched, and the controller must still complete a normal
   read in between. Any event the unit logs must name the controller and
   the probed page.
5. **Teardown.** Controller stopped and bus mastering cleared, every
   mapping revoked, the domain retired and detached with sealed evidence,
   its id released for exactly that retirement and allocatable again, the
   unit stopped and verified, and only then are the frames returned. On any
   failure the frames stay allocated.

## Findings in QEMU 8.2.2

- QEMU's AMD-Vi drops a DMA write to an IOVA with no leaf without an event
  record, and its NVMe and AHCI models complete the command with status 0. So the
  evidence of denial is the untouched memory, never a missing record. The
  canary read in particular would have landed if translation were off, and
  the revoked read if the unit had kept a stale translation.
- QEMU's `amd-iommu` device has no `dma-remap` property; translation is on
  for every device behind it.

## Not done

- AMD-Vi on a real chipset, and real controllers behind it.
- Production DMA stays off: `driver_security::native_binding_available`
  stays false.
